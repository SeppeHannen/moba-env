//! Every tunable number in the game. Game code reads these through `Game::balance()`.

use crate::abilities::{AbilityDef, AbilityEffect, Targeting};
use crate::champions::gravel::{Charge, Landslide, ShatterStrike, StoneSkin};
use crate::champions::mender::{Bind, Bulwark, Mend, Sanctuary};
use crate::champions::quill::{Focus, Longshot, Tumble, Volley};
use crate::champions::thorn::{Bramble, Hamstring, Hunt, Lunge};
use crate::champions::vesper::{ArcBolt, GravityWell, Starfall};
use crate::champions::{ChampionDef, ChampionKind};
use crate::items::{ItemDef, ItemId};
use crate::map::StructureKind;
use crate::stats::{StatMods, Stats};
use crate::unit::{MinionKind, MonsterKind};

#[derive(Clone, Debug, PartialEq)]
pub struct Balance {
    /// Bumped whenever a default value changes.
    pub version: u32,
    /// Indexed by `ChampionKind::index()`.
    pub champions: [ChampionDef; 5],
    pub combat: CombatBalance,
    pub structures: StructureBalance,
    pub economy: EconomyBalance,
    pub minions: MinionBalance,
    pub summoners: SummonerBalance,
    pub jungle: JungleBalance,
    /// Indexed by `ItemId::index()`.
    pub items: [ItemDef; crate::items::SHOP.len()],
    pub shop: ShopBalance,
    pub vision: VisionBalance,
    pub controller: ControllerBalance,
}

impl Balance {
    /// Give screen players time to read wave attacks. Keep the strategic benchmark
    /// on its calibrated balance and share every other stat between the two.
    pub(crate) fn player_match() -> Self {
        let mut balance = Self::default();
        for (kind, attacks_per_second) in [
            (MinionKind::Melee, 0.9),
            (MinionKind::Caster, 0.5),
            (MinionKind::Siege, 0.5),
            (MinionKind::Super, 0.67),
        ] {
            balance.minions.stats[kind.index()].attack_speed = attacks_per_second;
        }
        balance.combat.minion_projectile_speed = 1250.0;
        balance
    }

    pub fn item(&self, id: ItemId) -> &ItemDef {
        &self.items[id.index()]
    }

    pub fn champion(&self, kind: ChampionKind) -> &ChampionDef {
        &self.champions[kind.index()]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CombatBalance {
    pub champion_radius: f32,
    /// Melee and caster minions.
    pub minion_radius: f32,
    /// Siege and super minions.
    pub large_minion_radius: f32,
    /// Lane towers and core towers.
    pub tower_radius: f32,
    pub barracks_radius: f32,
    pub core_radius: f32,
    pub small_monster_radius: f32,
    pub buff_monster_radius: f32,
    pub epic_monster_radius: f32,
    pub ward_radius: f32,
    /// Homing projectile speed of ranged minion attacks.
    pub minion_projectile_speed: f32,
    /// Floor on effective move speed.
    pub min_move_speed: f32,
    /// Cap on effective attack speed.
    pub max_attack_speed: f32,
}

impl CombatBalance {
    pub fn structure_radius(&self, kind: StructureKind) -> f32 {
        match kind {
            StructureKind::Tower { .. } | StructureKind::CoreTower { .. } => self.tower_radius,
            StructureKind::Barracks { .. } => self.barracks_radius,
            StructureKind::Core => self.core_radius,
        }
    }

    pub fn monster_radius(&self, kind: MonsterKind) -> f32 {
        match kind {
            MonsterKind::HasteGuardian | MonsterKind::FuryGuardian => self.buff_monster_radius,
            MonsterKind::Ember | MonsterKind::Titan => self.epic_monster_radius,
            MonsterKind::Bat | MonsterKind::Golem | MonsterKind::Boar | MonsterKind::Lizard => {
                self.small_monster_radius
            }
        }
    }
}

/// Structure stats and the rules of towers, barracks, and the fountain.
/// Tower and core tower stats carry attack range and attack speed; per-kind arrays
/// are indexed by `MinionKind::index()`.
#[derive(Clone, Debug, PartialEq)]
pub struct StructureBalance {
    pub tower: Stats,
    pub core_tower: Stats,
    pub barracks: Stats,
    pub core: Stats,
    pub tower_projectile_speed: f32,
    /// Tower damage to a minion as a fraction of that minion's max HP.
    pub tower_minion_damage_frac: [f32; 4],
    /// Tower damage to a champion at ramp 0.
    pub tower_champion_damage: f32,
    /// Added fraction of `tower_champion_damage` for each ramp step.
    pub tower_ramp_step: f32,
    /// Ramp steps are capped here.
    pub tower_ramp_max: u8,
    /// A champion that hit an allied champion this recently draws tower fire.
    pub tower_aggro_secs: f32,
    pub barracks_respawn_secs: f32,
    /// Fraction of max HP and mana allied champions regain per second in their fountain.
    pub fountain_regen_frac: f32,
    /// True damage per second to enemies in a fountain.
    pub fountain_dps: f32,
}

impl StructureBalance {
    pub fn stats(&self, kind: StructureKind) -> Stats {
        match kind {
            StructureKind::Tower { .. } => self.tower,
            StructureKind::CoreTower { .. } => self.core_tower,
            StructureKind::Barracks { .. } => self.barracks,
            StructureKind::Core => self.core,
        }
    }
}

/// Gold, experience, and respawn numbers. Per-kind arrays are indexed by `MinionKind::index()`.
#[derive(Clone, Debug, PartialEq)]
pub struct EconomyBalance {
    pub starting_gold: f32,
    pub passive_gold_per_sec: f32,
    pub passive_gold_start_secs: f32,
    pub minion_gold: [f32; 4],
    pub kill_gold: f32,
    /// Split equally among assisting champions.
    pub assist_pool: f32,
    pub assist_window_secs: f32,
    pub tower_gold_each: f32,
    pub barracks_gold_each: f32,
    pub minion_xp: [f32; 4],
    pub xp_share_radius: f32,
    /// Fraction of the experience each champion gets when it is shared by two or more.
    pub xp_share_factor: f32,
    /// Experience to go from level 1 to 2.
    pub xp_base: f32,
    /// Added to the requirement for every further level.
    pub xp_step: f32,
    pub kill_xp_base: f32,
    pub kill_xp_per_level: f32,
    pub respawn_base_secs: f32,
    pub respawn_per_level_secs: f32,
    /// Game minutes after which respawn times start to grow.
    pub respawn_late_start_mins: f32,
    /// Fractional growth per game minute past `respawn_late_start_mins`.
    pub respawn_late_per_min: f32,
}

impl Default for EconomyBalance {
    fn default() -> EconomyBalance {
        EconomyBalance {
            starting_gold: 500.0,
            passive_gold_per_sec: 3.0,
            passive_gold_start_secs: 60.0,
            minion_gold: [26.0, 16.0, 75.0, 80.0],
            kill_gold: 500.0,
            assist_pool: 150.0,
            assist_window_secs: 10.0,
            tower_gold_each: 150.0,
            barracks_gold_each: 50.0,
            minion_xp: [60.0, 30.0, 90.0, 90.0],
            xp_share_radius: 1400.0,
            xp_share_factor: 0.65,
            xp_base: 420.0,
            xp_step: 40.0,
            kill_xp_base: 140.0,
            kill_xp_per_level: 30.0,
            respawn_base_secs: 4.0,
            respawn_per_level_secs: 2.5,
            respawn_late_start_mins: 15.0,
            respawn_late_per_min: 0.01,
        }
    }
}

/// Minion waves, stats, growth, and targeting. Per-kind arrays are indexed by
/// `MinionKind::index()`.
#[derive(Clone, Debug, PartialEq)]
pub struct MinionBalance {
    pub first_wave_secs: f32,
    pub wave_interval_secs: f32,
    pub melee_per_wave: u32,
    pub casters_per_wave: u32,
    /// Before `siege_late_start_secs`, wave `n` adds a siege minion when `n % every == every - 1`.
    pub siege_early_every: u32,
    /// The same rule from `siege_late_start_secs` on.
    pub siege_late_every: u32,
    pub siege_late_start_secs: f32,
    /// Stats of a minion spawned at game time zero.
    pub stats: [Stats; 4],
    /// Whether a kind's basic attack is a homing projectile.
    pub projectile: [bool; 4],
    /// Basic-attack windup as a fraction of the attack period.
    pub windup_frac: f32,
    /// Every this many seconds of game time, spawned minions gain the growth below.
    pub growth_interval_secs: f32,
    /// Fractional max HP gained per growth interval.
    pub hp_growth: f32,
    /// Fractional attack damage gained per growth interval.
    pub ad_growth: f32,
    /// Enemies this close (edge to edge) can be targeted.
    pub acquisition_range: f32,
    /// A chase ends when the minion is this far from where the chase began.
    pub leash_range: f32,
    /// An enemy champion that hit an allied champion within this distance of the minion draws its fire.
    pub assist_range: f32,
    /// How recently that hit must have landed.
    pub aggro_window_secs: f32,
    /// A minion that gave up a chase resumes targeting after this long at the latest.
    pub return_secs: f32,
    /// A lane waypoint counts as reached within this distance.
    pub waypoint_reach: f32,
}

impl Default for MinionBalance {
    fn default() -> MinionBalance {
        let unit = |max_hp, ad, attack_range, attack_speed, armor, mr| Stats {
            max_hp,
            ad,
            attack_range,
            attack_speed,
            armor,
            mr,
            move_speed: 325.0,
            ..Stats::default()
        };
        MinionBalance {
            first_wave_secs: 45.0,
            wave_interval_secs: 30.0,
            melee_per_wave: 3,
            casters_per_wave: 2,
            siege_early_every: 3,
            siege_late_every: 2,
            siege_late_start_secs: 1200.0,
            stats: [
                unit(480.0, 12.0, 110.0, 1.25, 0.0, 0.0),
                unit(300.0, 24.0, 550.0, 0.67, 0.0, 0.0),
                unit(900.0, 40.0, 300.0, 0.67, 30.0, 0.0),
                unit(1500.0, 120.0, 170.0, 0.85, 30.0, 30.0),
            ],
            projectile: [false, true, true, false],
            windup_frac: 0.25,
            growth_interval_secs: 90.0,
            hp_growth: 0.03,
            ad_growth: 0.02,
            acquisition_range: 500.0,
            leash_range: 800.0,
            assist_range: 600.0,
            aggro_window_secs: 2.0,
            return_secs: 3.0,
            waypoint_reach: 50.0,
        }
    }
}

/// Flash, Smite, and Heal (spec section 6.7). Smite's growth and Heal's amounts are
/// the builder's starting values, to be tuned by simulation. Ability haste does not
/// shorten these cooldowns.
#[derive(Clone, Debug, PartialEq)]
pub struct SummonerBalance {
    /// Farthest Flash goes toward its point.
    pub flash_range: f32,
    pub flash_cooldown_secs: f32,
    /// Edge to edge.
    pub smite_range: f32,
    /// True damage at level 1.
    pub smite_damage: f32,
    /// Added for each level after the first.
    pub smite_damage_per_level: f32,
    pub smite_cooldown_secs: f32,
    /// An allied champion this close (edge to edge) can share the heal.
    pub heal_range: f32,
    /// HP restored to each champion healed, at level 1.
    pub heal_amount: f32,
    /// Added for each level after the first.
    pub heal_per_level: f32,
    pub heal_cooldown_secs: f32,
}

impl Default for SummonerBalance {
    fn default() -> SummonerBalance {
        SummonerBalance {
            flash_range: 400.0,
            flash_cooldown_secs: 300.0,
            smite_range: 500.0,
            smite_damage: 450.0,
            smite_damage_per_level: 30.0,
            smite_cooldown_secs: 60.0,
            heal_range: 800.0,
            heal_amount: 90.0,
            heal_per_level: 15.0,
            heal_cooldown_secs: 240.0,
        }
    }
}

/// One kind of monster: its stats (attack range and speed included) and what killing
/// it pays. Small and buff monsters pay the credited killer; Ember and Titan pay every
/// member of the killer's team.
#[derive(Clone, Debug, PartialEq)]
pub struct MonsterDef {
    pub stats: Stats,
    pub gold: f32,
    pub xp: f32,
}

/// Jungle camps, camp buffs, and the epic objectives (spec sections 6.5, 6.6, and 6.9).
/// Monster stats are the builder's starting values: small camps soloable by Thorn at
/// level 1, buff camps by Thorn with Smite, Ember by about three champions before
/// 10:00, Titan by about four at 20:00.
#[derive(Clone, Debug, PartialEq)]
pub struct JungleBalance {
    pub camp_first_spawn_secs: f32,
    /// Counted from the death of the camp's last monster.
    pub small_camp_respawn_secs: f32,
    pub buff_camp_respawn_secs: f32,
    pub ember_first_spawn_secs: f32,
    /// Counted from Ember's death.
    pub ember_respawn_secs: f32,
    pub titan_first_spawn_secs: f32,
    pub titan_respawn_secs: f32,
    /// A monster farther than this from home leashes, and drops a target farther than
    /// this from its home.
    pub leash_range: f32,
    /// Basic-attack windup as a fraction of the attack period.
    pub windup_frac: f32,
    /// Indexed by `MonsterKind::index()`.
    pub monsters: [MonsterDef; 8],
    /// Duration of the Haste and Fury buffs.
    pub camp_buff_secs: f32,
    pub haste_ability_haste: f32,
    pub haste_mana_regen_pct: f32,
    /// True damage per second of the burn Fury-buffed attacks give.
    pub fury_burn_dps: f32,
    /// Duration of that burn and of the slow.
    pub fury_effect_secs: f32,
    /// Move speed reduction as a fraction.
    pub fury_slow: f32,
    pub ember_max_stacks: u8,
    /// Added to `damage_dealt_pct` of every champion of the team per stack.
    pub ember_damage_per_stack: f32,
    pub titan_blessing_secs: f32,
    pub titan_ad: f32,
    pub titan_ap: f32,
    /// Multiplier on recall time under the blessing.
    pub titan_recall_factor: f32,
    /// Allied minions this close (edge to edge) to a blessed champion are strengthened.
    pub titan_aura_range: f32,
    pub titan_minion_damage_dealt_pct: f32,
    pub titan_minion_damage_taken_pct: f32,
}

impl Default for JungleBalance {
    fn default() -> JungleBalance {
        let monster = |max_hp, ad, attack_speed, armor, mr, move_speed, gold, xp| MonsterDef {
            stats: Stats {
                max_hp,
                ad,
                attack_speed,
                armor,
                mr,
                attack_range: 125.0,
                move_speed,
                ..Stats::default()
            },
            gold,
            xp,
        };
        JungleBalance {
            camp_first_spawn_secs: 75.0,
            small_camp_respawn_secs: 135.0,
            buff_camp_respawn_secs: 300.0,
            ember_first_spawn_secs: 300.0,
            ember_respawn_secs: 300.0,
            titan_first_spawn_secs: 1200.0,
            titan_respawn_secs: 360.0,
            leash_range: 700.0,
            windup_frac: 0.25,
            // HasteGuardian, FuryGuardian, Bat, Golem, Boar, Lizard, Ember, Titan.
            monsters: [
                monster(1300.0, 38.0, 0.65, 12.0, 12.0, 330.0, 90.0, 150.0),
                monster(1300.0, 38.0, 0.65, 12.0, 12.0, 330.0, 90.0, 150.0),
                monster(300.0, 9.0, 0.7, 0.0, 0.0, 330.0, 15.0, 20.0),
                monster(800.0, 30.0, 0.67, 10.0, 10.0, 330.0, 25.0, 40.0),
                monster(400.0, 11.0, 0.67, 5.0, 5.0, 330.0, 20.0, 30.0),
                monster(550.0, 16.0, 0.7, 5.0, 5.0, 330.0, 25.0, 35.0),
                monster(4500.0, 120.0, 0.6, 40.0, 40.0, 330.0, 50.0, 200.0),
                monster(12000.0, 250.0, 0.6, 60.0, 60.0, 330.0, 300.0, 400.0),
            ],
            camp_buff_secs: 120.0,
            haste_ability_haste: 20.0,
            haste_mana_regen_pct: 0.5,
            fury_burn_dps: 12.0,
            fury_effect_secs: 3.0,
            fury_slow: 0.1,
            ember_max_stacks: 4,
            ember_damage_per_stack: 0.05,
            titan_blessing_secs: 180.0,
            titan_ad: 30.0,
            titan_ap: 45.0,
            titan_recall_factor: 0.5,
            titan_aura_range: 900.0,
            titan_minion_damage_dealt_pct: 0.5,
            titan_minion_damage_taken_pct: -0.4,
        }
    }
}

impl JungleBalance {
    pub fn monster(&self, kind: MonsterKind) -> &MonsterDef {
        &self.monsters[kind.index()]
    }
}

/// Shop rules that are numbers.
#[derive(Clone, Debug, PartialEq)]
pub struct ShopBalance {
    /// Fraction of an item's cost refunded when it is sold.
    pub sell_refund_frac: f32,
    /// HP one Health Potion restores in total.
    pub potion_heal: f32,
    /// Seconds over which a Health Potion restores it.
    pub potion_secs: f32,
}

impl Default for ShopBalance {
    fn default() -> ShopBalance {
        ShopBalance {
            sell_refund_frac: 0.7,
            potion_heal: 120.0,
            potion_secs: 15.0,
        }
    }
}

/// Sight, wards, and fog of war (spec section 6.12). Sight radii are edge to edge,
/// like every range.
#[derive(Clone, Debug, PartialEq)]
pub struct VisionBalance {
    pub champion_sight: f32,
    pub minion_sight: f32,
    /// Lane towers and core towers; barracks and cores give no vision.
    pub tower_sight: f32,
    pub stealth_ward_sight: f32,
    /// Sentry wards are also the only sources that see enemy stealth wards.
    pub sentry_ward_sight: f32,
    /// Each champion basic attack on a ward removes one.
    pub ward_hp: f32,
    pub stealth_ward_secs: f32,
    /// Stealth ward charges each champion starts with and recharges up to.
    pub ward_charges: u8,
    /// One charge comes back this often while below `ward_charges`.
    pub ward_recharge_secs: f32,
    /// Farthest a ward is placed from its champion's centre.
    pub ward_place_range: f32,
    /// Stealth wards per champion on the map; another removes the oldest.
    pub max_stealth_wards: u8,
    /// Sentry wards per champion on the map; another removes the oldest.
    pub max_sentry_wards: u8,
    /// How long a champion in a bush that damages an enemy champion stays revealed.
    pub reveal_secs: f32,
    /// An `AttackUnit` order ends once its target has been out of the team's vision
    /// this long.
    pub lose_target_secs: f32,
}

impl Default for VisionBalance {
    fn default() -> VisionBalance {
        VisionBalance {
            champion_sight: 1100.0,
            minion_sight: 800.0,
            tower_sight: 1200.0,
            stealth_ward_sight: 900.0,
            sentry_ward_sight: 900.0,
            ward_hp: 3.0,
            stealth_ward_secs: 90.0,
            ward_charges: 2,
            ward_recharge_secs: 120.0,
            ward_place_range: 600.0,
            max_stealth_wards: 3,
            max_sentry_wards: 1,
            reveal_secs: 1.0,
            lose_target_secs: 1.0,
        }
    }
}

/// How the standing-order controller carries out orders (spec section 7.2), and the
/// recall channel (spec section 6.11). Distances between units are edge to edge.
#[derive(Clone, Debug, PartialEq)]
pub struct ControllerBalance {
    /// `AttackMove` fights visible enemies this close on its way.
    pub attack_move_radius: f32,
    /// `Farm` and `Push` stand between these distances behind the lane's frontline,
    /// measured along the lane.
    pub farm_stand_min: f32,
    pub farm_stand_max: f32,
    /// `Farm` and `Push` go for a last hit they can land within this long, and plan
    /// last hits from the damage they expect to land on a minion within this long.
    pub last_hit_horizon_secs: f32,
    /// `Follow` closes in to this distance from the ally once beyond `follow_max`.
    pub follow_min: f32,
    pub follow_max: f32,
    /// Recall channel, before the Titan blessing's factor
    /// (see `jungle::recall_time_factor`).
    pub recall_secs: f32,
}

impl Default for ControllerBalance {
    fn default() -> ControllerBalance {
        ControllerBalance {
            attack_move_radius: 700.0,
            farm_stand_min: 150.0,
            farm_stand_max: 350.0,
            last_hit_horizon_secs: 2.0,
            follow_min: 300.0,
            follow_max: 450.0,
            recall_secs: 8.0,
        }
    }
}

fn item(name: &'static str, cost: f32, max_stack: u8, flat: Stats, mods: StatMods) -> ItemDef {
    ItemDef {
        name,
        cost,
        mods: StatMods { flat, ..mods },
        max_stack,
    }
}

/// The catalog in `ItemId::index()` order.
fn default_items() -> [ItemDef; crate::items::SHOP.len()] {
    let none = StatMods::default();
    let flat = Stats::default;
    [
        item("Iron Blade", 400.0, 1, Stats { ad: 12.0, ..flat() }, none),
        item(
            "Apprentice Tome",
            435.0,
            1,
            Stats { ap: 25.0, ..flat() },
            none,
        ),
        item(
            "Quick Dagger",
            300.0,
            1,
            flat(),
            StatMods {
                attack_speed_pct: 0.15,
                ..none
            },
        ),
        item(
            "Padded Vest",
            300.0,
            1,
            Stats {
                armor: 90.0,
                ..flat()
            },
            none,
        ),
        item(
            "Woven Cloak",
            400.0,
            1,
            Stats {
                mr: 100.0,
                ..flat()
            },
            none,
        ),
        item(
            "Vitality Gem",
            400.0,
            1,
            Stats {
                max_hp: 750.0,
                ..flat()
            },
            none,
        ),
        item(
            "Mana Crystal",
            350.0,
            1,
            Stats {
                max_mana: 250.0,
                ..flat()
            },
            none,
        ),
        item(
            "Boots",
            300.0,
            1,
            Stats {
                move_speed: 45.0,
                ..flat()
            },
            none,
        ),
        item(
            "Warcleaver",
            3000.0,
            1,
            Stats {
                ad: 50.0,
                ability_haste: 15.0,
                ..flat()
            },
            none,
        ),
        item(
            "Stormbow",
            2800.0,
            1,
            Stats { ad: 25.0, ..flat() },
            StatMods {
                attack_speed_pct: 0.35,
                ..none
            },
        ),
        item(
            "Archmage Staff",
            3000.0,
            1,
            Stats {
                ap: 90.0,
                ability_haste: 15.0,
                ..flat()
            },
            none,
        ),
        item(
            "Focus Orb",
            2600.0,
            1,
            Stats {
                ap: 60.0,
                max_mana: 400.0,
                ability_haste: 20.0,
                ..flat()
            },
            none,
        ),
        item(
            "Bastion Plate",
            2800.0,
            1,
            Stats {
                max_hp: 2000.0,
                armor: 225.0,
                ..flat()
            },
            none,
        ),
        item(
            "Null Mantle",
            2800.0,
            1,
            Stats {
                max_hp: 1750.0,
                mr: 250.0,
                ..flat()
            },
            none,
        ),
        item(
            "Spirit Charm",
            2000.0,
            1,
            Stats {
                max_hp: 1250.0,
                ability_haste: 20.0,
                mana_regen: 3.0,
                ..flat()
            },
            none,
        ),
        item("Health Potion", 50.0, 5, flat(), none),
        item("Sentry Ward", 75.0, 2, flat(), none),
        item(
            "Forge Hammer",
            1050.0,
            1,
            Stats { ad: 25.0, ..flat() },
            none,
        ),
        item(
            "Gale Knife",
            950.0,
            1,
            Stats { ad: 12.0, ..flat() },
            StatMods {
                attack_speed_pct: 0.2,
                ..none
            },
        ),
        item("Sun Codex", 1100.0, 1, Stats { ap: 50.0, ..flat() }, none),
        item(
            "Moon Chalice",
            1000.0,
            1,
            Stats {
                ap: 25.0,
                max_mana: 300.0,
                ..flat()
            },
            none,
        ),
        item(
            "Stone Guard",
            950.0,
            1,
            Stats {
                armor: 100.0,
                max_hp: 800.0,
                ..flat()
            },
            none,
        ),
        item(
            "Veil Hood",
            1050.0,
            1,
            Stats {
                mr: 110.0,
                max_hp: 800.0,
                ..flat()
            },
            none,
        ),
        item(
            "Rain Bell",
            950.0,
            1,
            Stats {
                max_hp: 750.0,
                mana_regen: 2.0,
                ..flat()
            },
            none,
        ),
        item(
            "Wind String",
            850.0,
            1,
            flat(),
            StatMods {
                attack_speed_pct: 0.3,
                ..none
            },
        ),
        item(
            "Glass Dial",
            800.0,
            1,
            Stats {
                ability_haste: 10.0,
                max_mana: 250.0,
                ..flat()
            },
            none,
        ),
        item(
            "Rune Mail",
            900.0,
            1,
            Stats {
                armor: 90.0,
                mr: 100.0,
                ..flat()
            },
            none,
        ),
        item(
            "Ash Pike",
            2850.0,
            1,
            Stats {
                ad: 40.0,
                max_hp: 1000.0,
                armor: 100.0,
                ..flat()
            },
            none,
        ),
        item(
            "Tempest Edge",
            2950.0,
            1,
            Stats { ad: 40.0, ..flat() },
            StatMods {
                attack_speed_pct: 0.3,
                ..none
            },
        ),
        item(
            "Dawn Splitter",
            3200.0,
            1,
            Stats { ad: 65.0, ..flat() },
            none,
        ),
        item(
            "Frost Lens",
            2800.0,
            1,
            Stats {
                ap: 65.0,
                max_hp: 900.0,
                mr: 110.0,
                ..flat()
            },
            none,
        ),
        item(
            "Night Bloom",
            3100.0,
            1,
            Stats {
                ap: 110.0,
                ..flat()
            },
            none,
        ),
        item(
            "Spark Needle",
            2700.0,
            1,
            Stats { ap: 55.0, ..flat() },
            StatMods {
                attack_speed_pct: 0.4,
                ..none
            },
        ),
        item(
            "Ironroot",
            2700.0,
            1,
            Stats {
                max_hp: 1000.0,
                armor: 190.0,
                mr: 125.0,
                ..flat()
            },
            none,
        ),
        item(
            "Tide Beacon",
            2350.0,
            1,
            Stats {
                ap: 35.0,
                mana_regen: 4.0,
                max_hp: 800.0,
                max_mana: 350.0,
                ..flat()
            },
            none,
        ),
        item(
            "Blood Banner",
            2550.0,
            1,
            Stats {
                ad: 20.0,
                max_hp: 1650.0,
                mana_regen: 3.0,
                ..flat()
            },
            StatMods {
                attack_speed_pct: 0.2,
                ..none
            },
        ),
    ]
}

impl Default for Balance {
    fn default() -> Balance {
        Balance {
            version: 6,
            champions: default_champions(),
            combat: CombatBalance {
                champion_radius: 35.0,
                minion_radius: 25.0,
                large_minion_radius: 35.0,
                tower_radius: 90.0,
                barracks_radius: 120.0,
                core_radius: 150.0,
                small_monster_radius: 30.0,
                buff_monster_radius: 60.0,
                epic_monster_radius: 120.0,
                ward_radius: 10.0,
                minion_projectile_speed: 2000.0,
                min_move_speed: 110.0,
                max_attack_speed: 2.5,
            },
            structures: StructureBalance {
                tower: tower_stats(2700.0),
                core_tower: tower_stats(3750.0),
                barracks: hp_only(3750.0),
                core: hp_only(6000.0),
                tower_projectile_speed: 1200.0,
                tower_minion_damage_frac: [0.40, 0.40, 0.14, 0.07],
                tower_champion_damage: 160.0,
                tower_ramp_step: 0.4,
                tower_ramp_max: 3,
                tower_aggro_secs: 2.0,
                barracks_respawn_secs: 240.0,
                fountain_regen_frac: 0.10,
                fountain_dps: 1000.0,
            },
            economy: EconomyBalance::default(),
            minions: MinionBalance::default(),
            summoners: SummonerBalance::default(),
            jungle: JungleBalance::default(),
            items: default_items(),
            shop: ShopBalance::default(),
            vision: VisionBalance::default(),
            controller: ControllerBalance::default(),
        }
    }
}

fn tower_stats(max_hp: f32) -> Stats {
    Stats {
        max_hp,
        armor: 40.0,
        mr: 40.0,
        attack_speed: 0.83,
        attack_range: 775.0,
        ..Stats::default()
    }
}

fn hp_only(max_hp: f32) -> Stats {
    Stats {
        max_hp,
        ..Stats::default()
    }
}

/// Spec section 6.7 base stats. Mana (except Vesper's), regeneration, and
/// growth are the builder's starting values, to be tuned by simulation.
fn default_champions() -> [ChampionDef; 5] {
    let melee = |base: Stats, growth: Stats, abilities| ChampionDef {
        base,
        growth,
        ranged: false,
        projectile_speed: 0.0,
        windup_frac: 0.25,
        abilities,
    };
    let ranged = |base: Stats, growth: Stats, abilities| ChampionDef {
        base,
        growth,
        ranged: true,
        projectile_speed: 2000.0,
        windup_frac: 0.25,
        abilities,
    };
    [
        // Gravel
        melee(
            Stats {
                max_hp: 650.0,
                hp_regen: 1.8,
                max_mana: 300.0,
                mana_regen: 1.4,
                ad: 64.0,
                armor: 34.0,
                mr: 32.0,
                attack_speed: 0.65,
                attack_range: 175.0,
                move_speed: 345.0,
                ..Stats::default()
            },
            Stats {
                max_hp: 200.0,
                hp_regen: 0.1,
                max_mana: 40.0,
                mana_regen: 0.08,
                ad: 3.5,
                armor: 2.1,
                mr: 2.6,
                attack_speed: 0.015,
                ..Stats::default()
            },
            gravel_abilities(),
        ),
        // Thorn
        melee(
            Stats {
                max_hp: 620.0,
                hp_regen: 1.7,
                max_mana: 280.0,
                mana_regen: 1.4,
                ad: 66.0,
                armor: 32.0,
                mr: 32.0,
                attack_speed: 0.68,
                attack_range: 150.0,
                move_speed: 350.0,
                ..Stats::default()
            },
            Stats {
                max_hp: 190.0,
                hp_regen: 0.1,
                max_mana: 38.0,
                mana_regen: 0.08,
                ad: 3.5,
                armor: 8.0,
                mr: 2.6,
                attack_speed: 0.016,
                ..Stats::default()
            },
            thorn_abilities(),
        ),
        // Vesper
        ranged(
            Stats {
                max_hp: 560.0,
                hp_regen: 1.2,
                max_mana: 500.0,
                mana_regen: 1.6,
                ad: 52.0,
                armor: 22.0,
                mr: 30.0,
                attack_speed: 0.625,
                attack_range: 525.0,
                move_speed: 335.0,
                ..Stats::default()
            },
            Stats {
                max_hp: 170.0,
                hp_regen: 0.1,
                max_mana: 30.0,
                mana_regen: 0.08,
                ad: 2.8,
                armor: 7.6,
                mr: 2.0,
                attack_speed: 0.01,
                ..Stats::default()
            },
            vesper_abilities(),
        ),
        // Quill
        ranged(
            Stats {
                max_hp: 590.0,
                hp_regen: 1.3,
                max_mana: 300.0,
                mana_regen: 1.4,
                ad: 60.0,
                armor: 25.0,
                mr: 30.0,
                attack_speed: 0.66,
                attack_range: 600.0,
                move_speed: 330.0,
                ..Stats::default()
            },
            Stats {
                max_hp: 176.0,
                hp_regen: 0.1,
                max_mana: 35.0,
                mana_regen: 0.08,
                ad: 3.0,
                armor: 7.4,
                mr: 2.0,
                attack_speed: 0.02,
                ..Stats::default()
            },
            quill_abilities(),
        ),
        // Mender
        ranged(
            Stats {
                max_hp: 570.0,
                hp_regen: 1.2,
                max_mana: 400.0,
                mana_regen: 2.0,
                ad: 50.0,
                armor: 26.0,
                mr: 30.0,
                attack_speed: 0.625,
                attack_range: 550.0,
                move_speed: 335.0,
                ..Stats::default()
            },
            Stats {
                max_hp: 80.0,
                hp_regen: 0.1,
                max_mana: 40.0,
                mana_regen: 0.08,
                ad: 10.0,
                armor: 7.6,
                mr: 2.0,
                attack_speed: 0.03,
                ..Stats::default()
            },
            mender_abilities(),
        ),
    ]
}

/// Spec section 6.7 Vesper kit. Per-rank numbers are the builder's starting values,
/// to be tuned by simulation.
fn vesper_abilities() -> [AbilityDef; 4] {
    [
        AbilityDef {
            name: "Arc Bolt",
            targeting: Targeting::Point,
            range: 1000.0,
            cooldown: [6.0, 5.5, 5.0, 4.5, 4.0],
            mana: [50.0, 55.0, 60.0, 65.0, 70.0],
            effect: AbilityEffect::ArcBolt(ArcBolt {
                damage: [190.0, 275.0, 355.0, 380.0, 405.0],
                ap_ratio: 0.18,
                speed: 1600.0,
                width: 70.0,
            }),
        },
        AbilityDef {
            name: "Gravity Well",
            targeting: Targeting::Point,
            range: 850.0,
            cooldown: [14.0, 13.0, 12.0, 11.0, 10.0],
            mana: [70.0, 75.0, 80.0, 85.0, 90.0],
            effect: AbilityEffect::GravityWell(GravityWell {
                damage: [165.0, 260.0, 355.0, 385.0, 415.0],
                ap_ratio: 0.15,
                radius: 225.0,
                delay_secs: 0.75,
                stun_secs: 1.0,
            }),
        },
        AbilityDef {
            name: "Blink",
            targeting: Targeting::Point,
            range: 400.0,
            cooldown: [18.0, 16.5, 15.0, 13.5, 12.0],
            mana: [60.0; 5],
            effect: AbilityEffect::Blink,
        },
        AbilityDef {
            name: "Starfall",
            targeting: Targeting::Point,
            range: 900.0,
            cooldown: [100.0, 85.0, 70.0, 0.0, 0.0],
            mana: [100.0, 100.0, 100.0, 0.0, 0.0],
            effect: AbilityEffect::Starfall(Starfall {
                damage: [355.0, 410.0, 465.0],
                ap_ratio: 0.27,
                radius: 350.0,
                duration_secs: 2.0,
                pulses: 4,
            }),
        },
    ]
}

/// Spec section 6.7 Gravel kit. Per-rank numbers are the builder's starting values,
/// to be tuned by simulation.
fn gravel_abilities() -> [AbilityDef; 4] {
    [
        AbilityDef {
            name: "Shatter Strike",
            targeting: Targeting::SelfCast,
            range: 0.0,
            cooldown: [8.0, 7.5, 7.0, 6.5, 6.0],
            mana: [30.0; 5],
            effect: AbilityEffect::ShatterStrike(ShatterStrike {
                bonus: [190.0, 345.0, 505.0, 550.0, 595.0],
                ad_ratio: 0.09,
                slow: 0.3,
                slow_secs: 1.5,
                window_secs: 4.0,
            }),
        },
        AbilityDef {
            name: "Stone Skin",
            targeting: Targeting::SelfCast,
            range: 0.0,
            cooldown: [16.0, 15.0, 14.0, 13.0, 12.0],
            mana: [60.0, 65.0, 70.0, 75.0, 80.0],
            effect: AbilityEffect::StoneSkin(StoneSkin {
                shield: [35.0, 55.0, 70.0, 90.0, 105.0],
                hp_ratio: 0.03,
                armor: [10.0, 12.5, 15.0, 17.5, 20.0],
                duration_secs: 3.0,
            }),
        },
        AbilityDef {
            name: "Charge",
            targeting: Targeting::Point,
            range: 450.0,
            cooldown: [14.0, 13.0, 12.0, 11.0, 10.0],
            mana: [50.0, 55.0, 60.0, 65.0, 70.0],
            effect: AbilityEffect::Charge(Charge {
                damage: [375.0, 595.0, 815.0, 885.0, 950.0],
                ad_ratio: 0.15,
                speed: 1200.0,
                stun_secs: 0.75,
            }),
        },
        AbilityDef {
            name: "Landslide",
            targeting: Targeting::SelfCast,
            range: 0.0,
            cooldown: [110.0, 95.0, 80.0, 0.0, 0.0],
            mana: [100.0, 100.0, 100.0, 0.0, 0.0],
            effect: AbilityEffect::Landslide(Landslide {
                damage: [630.0, 745.0, 865.0],
                ad_ratio: 0.18,
                radius: 350.0,
                delay_secs: 0.5,
                stun_secs: 1.0,
            }),
        },
    ]
}

/// Spec section 6.7 Thorn kit. Per-rank numbers are the builder's starting values,
/// to be tuned by simulation. Dash speeds stay far above any move speed, since a
/// dash after a unit has no time limit.
fn thorn_abilities() -> [AbilityDef; 4] {
    [
        AbilityDef {
            name: "Lunge",
            targeting: Targeting::EnemyUnit,
            range: 500.0,
            cooldown: [10.0, 9.0, 8.0, 7.0, 6.0],
            mana: [40.0; 5],
            effect: AbilityEffect::Lunge(Lunge {
                damage: [270.0, 410.0, 545.0, 585.0, 625.0],
                ad_ratio: 0.18,
                speed: 1500.0,
            }),
        },
        AbilityDef {
            name: "Bramble",
            targeting: Targeting::SelfCast,
            range: 0.0,
            cooldown: [9.0, 8.5, 8.0, 7.5, 7.0],
            mana: [45.0, 50.0, 55.0, 60.0, 65.0],
            effect: AbilityEffect::Bramble(Bramble {
                damage: [225.0, 365.0, 500.0, 540.0, 580.0],
                ad_ratio: 0.12,
                radius: 300.0,
                heal: [8.0, 11.0, 14.0, 17.0, 20.0],
                heal_champion_or_monster: [25.0, 35.0, 45.0, 55.0, 65.0],
            }),
        },
        AbilityDef {
            name: "Hamstring",
            targeting: Targeting::EnemyUnit,
            range: 300.0,
            cooldown: [12.0, 11.0, 10.0, 9.0, 8.0],
            mana: [40.0; 5],
            effect: AbilityEffect::Hamstring(Hamstring {
                damage: [225.0, 340.0, 455.0, 490.0, 520.0],
                ad_ratio: 0.15,
                slow: 0.4,
                slow_secs: 2.0,
            }),
        },
        AbilityDef {
            name: "Hunt",
            targeting: Targeting::EnemyChampion,
            range: 900.0,
            cooldown: [100.0, 85.0, 70.0, 0.0, 0.0],
            mana: [100.0, 100.0, 100.0, 0.0, 0.0],
            effect: AbilityEffect::Hunt(Hunt {
                damage: [340.0, 410.0, 475.0],
                ad_ratio: 0.225,
                missing_hp_ratio: [0.2, 0.25, 0.3],
                speed: 2000.0,
            }),
        },
    ]
}

/// Spec section 6.7 Quill kit. Per-rank numbers are the builder's starting values,
/// to be tuned by simulation.
fn quill_abilities() -> [AbilityDef; 4] {
    [
        AbilityDef {
            name: "Volley",
            targeting: Targeting::Point,
            range: 600.0,
            cooldown: [8.0, 7.5, 7.0, 6.5, 6.0],
            mana: [50.0, 55.0, 60.0, 65.0, 70.0],
            effect: AbilityEffect::Volley(Volley {
                damage: [245.0, 390.0, 535.0, 580.0, 625.0],
                ad_ratio: 0.21,
                width: 250.0,
            }),
        },
        AbilityDef {
            name: "Focus",
            targeting: Targeting::SelfCast,
            range: 0.0,
            cooldown: [16.0, 15.0, 14.0, 13.0, 12.0],
            mana: [40.0; 5],
            effect: AbilityEffect::Focus(Focus {
                attack_speed_pct: 0.4,
                duration_secs: 4.0,
            }),
        },
        AbilityDef {
            name: "Tumble",
            targeting: Targeting::Point,
            range: 300.0,
            cooldown: [16.0, 14.5, 13.0, 11.5, 10.0],
            mana: [40.0; 5],
            effect: AbilityEffect::Tumble(Tumble { speed: 1200.0 }),
        },
        AbilityDef {
            name: "Longshot",
            targeting: Targeting::Point,
            range: 3000.0,
            cooldown: [120.0, 100.0, 80.0, 0.0, 0.0],
            mana: [100.0, 100.0, 100.0, 0.0, 0.0],
            effect: AbilityEffect::Longshot(Longshot {
                damage: [610.0, 720.0, 830.0],
                ad_ratio: 0.3,
                speed: 2000.0,
                width: 120.0,
            }),
        },
    ]
}

/// Spec section 6.7 Mender kit. Per-rank numbers are the builder's starting values,
/// to be tuned by simulation.
fn mender_abilities() -> [AbilityDef; 4] {
    [
        AbilityDef {
            name: "Bind",
            targeting: Targeting::Point,
            range: 900.0,
            cooldown: [7.2, 6.6, 6.0, 5.4, 4.8],
            mana: [60.0, 65.0, 70.0, 75.0, 80.0],
            effect: AbilityEffect::Bind(Bind {
                damage: [455.0, 715.0, 970.0, 1050.0, 1130.0],
                ap_ratio: 0.15,
                speed: 1200.0,
                width: 70.0,
                root_secs: 1.5,
            }),
        },
        AbilityDef {
            name: "Mend",
            targeting: Targeting::AllyChampion,
            range: 700.0,
            cooldown: [10.0, 9.5, 9.0, 8.5, 8.0],
            mana: [60.0, 70.0, 80.0, 90.0, 100.0],
            effect: AbilityEffect::Mend(Mend {
                heal: [18.0, 24.0, 30.0, 36.0, 42.0],
                ap_ratio: 0.4,
            }),
        },
        AbilityDef {
            name: "Bulwark",
            targeting: Targeting::OtherAllyChampion,
            range: 700.0,
            cooldown: [14.0, 13.0, 12.0, 11.0, 10.0],
            mana: [50.0, 55.0, 60.0, 65.0, 70.0],
            effect: AbilityEffect::Bulwark(Bulwark {
                shield: [60.0, 90.0, 120.0, 150.0, 180.0],
                ap_ratio: 0.4,
                duration_secs: 2.5,
                move_speed_pct: 0.2,
            }),
        },
        AbilityDef {
            name: "Sanctuary",
            targeting: Targeting::Point,
            range: 700.0,
            cooldown: [120.0, 105.0, 90.0, 0.0, 0.0],
            mana: [100.0, 100.0, 100.0, 0.0, 0.0],
            effect: AbilityEffect::Sanctuary(Sanctuary {
                heal: [45.0, 75.0, 105.0],
                ap_ratio: 0.5,
                radius: 400.0,
                duration_secs: 3.0,
                pulses: 6,
                damage_reduction: 0.25,
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Role;

    #[test]
    fn champion_defs_indexed_by_kind() {
        let b = Balance::default();
        assert_eq!(b.version, 6);
        let gravel = b.champion(ChampionKind::for_role(Role::Top));
        assert_eq!((gravel.base.max_hp, gravel.base.ad), (650.0, 64.0));
        assert!(!gravel.ranged);
        let vesper = b.champion(ChampionKind::Vesper);
        assert_eq!(
            (vesper.base.max_mana, vesper.base.attack_range),
            (500.0, 525.0)
        );
        let mender = b.champion(ChampionKind::Mender);
        assert_eq!((mender.base.max_hp, mender.base.move_speed), (570.0, 335.0));
        assert!(mender.ranged);
    }
}
