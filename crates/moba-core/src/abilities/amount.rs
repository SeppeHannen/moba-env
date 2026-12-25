//! Caster-side spell values shared by cast resolution and player observations.
//! Never inspect a target here. Contact bonuses and mitigation happen later.

use super::AbilityEffect;
use crate::balance::SummonerBalance;
use crate::stats::Stats;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AmountKind {
    Physical,
    BonusPhysical,
    Magic,
    TrueDamage,
    Healing,
    Shield,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScalingStat {
    AttackDamage,
    AbilityPower,
    MaxHealth,
    LevelsGained,
}

/// The primary amount per target across all pulses. A bonus on a basic attack
/// excludes the attack itself. A missing-health term is evaluated only on contact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpellAmount {
    pub kind: AmountKind,
    pub base: f32,
    pub stat: ScalingStat,
    pub stat_value: f32,
    pub ratio: f32,
    pub total: f32,
    pub pulses: u32,
    pub missing_health_ratio: f32,
}

impl SpellAmount {
    /// Evaluate the rank's formula once, before any target-dependent effects.
    fn scaled(kind: AmountKind, base: f32, stat: ScalingStat, stat_value: f32, ratio: f32) -> Self {
        Self {
            kind,
            base,
            stat,
            stat_value,
            ratio,
            total: base + ratio * stat_value,
            pulses: 1,
            missing_health_ratio: 0.0,
        }
    }

    /// Use the caster's effective attack damage.
    pub(crate) fn physical(base: f32, ratio: f32, stats: &Stats) -> Self {
        Self::scaled(
            AmountKind::Physical,
            base,
            ScalingStat::AttackDamage,
            stats.ad,
            ratio,
        )
    }

    /// Use effective ability power for magic damage, healing or shielding.
    pub(crate) fn powered(kind: AmountKind, base: f32, ratio: f32, stats: &Stats) -> Self {
        Self::scaled(kind, base, ScalingStat::AbilityPower, stats.ap, ratio)
    }

    /// Scale a shield from maximum health, independent of current injuries.
    pub(crate) fn health_shield(base: f32, ratio: f32, stats: &Stats) -> Self {
        Self::scaled(
            AmountKind::Shield,
            base,
            ScalingStat::MaxHealth,
            stats.max_hp,
            ratio,
        )
    }

    /// Return Smite's raw true damage at the caster's level.
    pub fn smite(b: &SummonerBalance, level: u8) -> Self {
        Self::scaled(
            AmountKind::TrueDamage,
            b.smite_damage,
            ScalingStat::LevelsGained,
            f32::from(level.saturating_sub(1)),
            b.smite_damage_per_level,
        )
    }

    /// Return Heal's raw healing per recipient at the caster's level.
    pub fn heal(b: &SummonerBalance, level: u8) -> Self {
        Self::scaled(
            AmountKind::Healing,
            b.heal_amount,
            ScalingStat::LevelsGained,
            f32::from(level.saturating_sub(1)),
            b.heal_per_level,
        )
    }
}

impl AbilityEffect {
    /// Preview the current rank or rank one before learning a skill.
    pub fn preview(&self, rank: u8, stats: &Stats) -> Option<SpellAmount> {
        let index = usize::from(rank.saturating_sub(1));
        Some(match self {
            Self::Blink | Self::Focus(_) | Self::Tumble(_) => return None,
            Self::ShatterStrike(p) => p.amount(index, stats),
            Self::StoneSkin(p) => p.amount(index, stats),
            Self::Charge(p) => p.amount(index, stats),
            Self::Landslide(p) => p.amount(index, stats),
            Self::Lunge(p) => p.amount(index, stats),
            Self::Bramble(p) => p.amount(index, stats),
            Self::Hamstring(p) => p.amount(index, stats),
            Self::Hunt(p) => p.amount(index, stats),
            Self::ArcBolt(p) => p.amount(index, stats),
            Self::GravityWell(p) => p.amount(index, stats),
            Self::Starfall(p) => p.amount(index, stats),
            Self::Volley(p) => p.amount(index, stats),
            Self::Longshot(p) => p.amount(index, stats),
            Self::Bind(p) => p.amount(index, stats),
            Self::Mend(p) => p.amount(index, stats),
            Self::Bulwark(p) => p.amount(index, stats),
            Self::Sanctuary(p) => p.amount(index, stats),
        })
    }
}
