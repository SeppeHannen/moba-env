use crate::balance::CombatBalance;
use std::ops::Add;

/// A unit's numeric attributes. Used for base stats, per-level growth, flat
/// modifiers, and the effective stats a unit currently has.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub max_hp: f32,
    pub hp_regen: f32,
    pub max_mana: f32,
    pub mana_regen: f32,
    pub ad: f32,
    pub ap: f32,
    pub armor: f32,
    pub mr: f32,
    pub attack_speed: f32,
    pub attack_range: f32,
    pub move_speed: f32,
    pub ability_haste: f32,
}

impl Stats {
    /// Every attribute multiplied by `f`.
    pub fn scaled(self, f: f32) -> Stats {
        Stats {
            max_hp: self.max_hp * f,
            hp_regen: self.hp_regen * f,
            max_mana: self.max_mana * f,
            mana_regen: self.mana_regen * f,
            ad: self.ad * f,
            ap: self.ap * f,
            armor: self.armor * f,
            mr: self.mr * f,
            attack_speed: self.attack_speed * f,
            attack_range: self.attack_range * f,
            move_speed: self.move_speed * f,
            ability_haste: self.ability_haste * f,
        }
    }
}

impl Add for Stats {
    type Output = Stats;
    fn add(self, o: Stats) -> Stats {
        Stats {
            max_hp: self.max_hp + o.max_hp,
            hp_regen: self.hp_regen + o.hp_regen,
            max_mana: self.max_mana + o.max_mana,
            mana_regen: self.mana_regen + o.mana_regen,
            ad: self.ad + o.ad,
            ap: self.ap + o.ap,
            armor: self.armor + o.armor,
            mr: self.mr + o.mr,
            attack_speed: self.attack_speed + o.attack_speed,
            attack_range: self.attack_range + o.attack_range,
            move_speed: self.move_speed + o.move_speed,
            ability_haste: self.ability_haste + o.ability_haste,
        }
    }
}

/// Modifiers from statuses and items. Percentages are fractions (`0.4` is +40%).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatMods {
    pub flat: Stats,
    pub attack_speed_pct: f32,
    pub move_speed_pct: f32,
    pub mana_regen_pct: f32,
    pub damage_dealt_pct: f32,
    pub damage_taken_pct: f32,
}

impl Add for StatMods {
    type Output = StatMods;
    fn add(self, o: StatMods) -> StatMods {
        StatMods {
            flat: self.flat + o.flat,
            attack_speed_pct: self.attack_speed_pct + o.attack_speed_pct,
            move_speed_pct: self.move_speed_pct + o.move_speed_pct,
            mana_regen_pct: self.mana_regen_pct + o.mana_regen_pct,
            damage_dealt_pct: self.damage_dealt_pct + o.damage_dealt_pct,
            damage_taken_pct: self.damage_taken_pct + o.damage_taken_pct,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DamageType {
    Physical,
    Magic,
    True,
}

/// The resist that halves damage: armor or magic resist `r` leaves
/// `RESIST_SCALE / (RESIST_SCALE + r)` of it (a fixed rule of the game).
pub const RESIST_SCALE: f32 = 100.0;

/// The ability haste that halves cooldowns: haste `h` leaves
/// `HASTE_SCALE / (HASTE_SCALE + h)` of a cooldown (a fixed rule of the game).
pub const HASTE_SCALE: f32 = 100.0;

/// Damage left after armor (physical) or magic resist (magic); true damage is unchanged.
/// Negative resists count as zero.
pub fn mitigate(amount: f32, kind: DamageType, armor: f32, mr: f32) -> f32 {
    let resist = match kind {
        DamageType::Physical => armor,
        DamageType::Magic => mr,
        DamageType::True => return amount,
    };
    amount * RESIST_SCALE / (RESIST_SCALE + resist.max(0.0))
}

/// Cooldown in seconds after ability haste; negative haste counts as zero.
pub fn hasted_cooldown(base_secs: f32, haste: f32) -> f32 {
    base_secs * HASTE_SCALE / (HASTE_SCALE + haste.max(0.0))
}

/// Effective stats from base stats, summed modifiers, and the strongest slow
/// (a fraction in `[0, 1]`). Move speed has a floor for units that can move at all
/// (base plus flat above zero) and is zero otherwise; attack speed has a cap; mana
/// regeneration scales with `mana_regen_pct`.
pub fn effective_stats(b: &CombatBalance, base: &Stats, mods: &StatMods, slow: f32) -> Stats {
    let mut s = *base + mods.flat;
    let slow = slow.clamp(0.0, 1.0);
    s.move_speed = if s.move_speed > 0.0 {
        (s.move_speed * (1.0 + mods.move_speed_pct) * (1.0 - slow)).max(b.min_move_speed)
    } else {
        0.0
    };
    s.attack_speed =
        (s.attack_speed * (1.0 + mods.attack_speed_pct)).clamp(0.0, b.max_attack_speed);
    s.mana_regen *= (1.0 + mods.mana_regen_pct).max(0.0);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::balance::Balance;

    #[test]
    fn mitigation_formula() {
        assert_eq!(mitigate(100.0, DamageType::Physical, 100.0, 0.0), 50.0);
        assert_eq!(mitigate(100.0, DamageType::True, 300.0, 300.0), 100.0);
        assert_eq!(mitigate(100.0, DamageType::Magic, 0.0, -20.0), 100.0);
    }

    #[test]
    fn haste_formula() {
        assert_eq!(hasted_cooldown(10.0, 100.0), 5.0);
        assert_eq!(hasted_cooldown(10.0, 0.0), 10.0);
    }

    #[test]
    fn effective_stats_apply_mods_slow_floor_and_cap() {
        let b = Balance::default().combat;
        let base = Stats {
            move_speed: 340.0,
            attack_speed: 0.65,
            ad: 60.0,
            ..Stats::default()
        };
        let mods = StatMods {
            flat: Stats {
                move_speed: 60.0,
                ad: 10.0,
                ..Stats::default()
            },
            move_speed_pct: 0.25,
            attack_speed_pct: 1.0,
            ..StatMods::default()
        };
        let s = effective_stats(&b, &base, &mods, 0.5);
        assert_eq!(s.move_speed, 250.0);
        assert_eq!(s.attack_speed, 1.3);
        assert_eq!(s.ad, 70.0);
        let crippled = effective_stats(&b, &base, &StatMods::default(), 0.9);
        assert_eq!(crippled.move_speed, b.min_move_speed);
        let fast = StatMods {
            attack_speed_pct: 10.0,
            ..StatMods::default()
        };
        assert_eq!(
            effective_stats(&b, &base, &fast, 0.0).attack_speed,
            b.max_attack_speed
        );
    }

    #[test]
    fn units_without_move_speed_stay_at_zero() {
        let b = Balance::default().combat;
        let slowed = effective_stats(&b, &Stats::default(), &StatMods::default(), 0.5);
        assert_eq!(slowed.move_speed, 0.0);
        let hasted = StatMods {
            move_speed_pct: 0.5,
            ..StatMods::default()
        };
        assert_eq!(
            effective_stats(&b, &Stats::default(), &hasted, 0.0).move_speed,
            0.0
        );
    }
}
