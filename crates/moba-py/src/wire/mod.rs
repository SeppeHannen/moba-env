//! The wire format: how observations, commands, events, the catalog, snapshots, and
//! stats cross between Python and the engine. `_core.pyi` documents it for Python.
//!
//! Values go out as serde mirrors of the core types, which `pythonize` turns into
//! plain Python data: a core struct field for field under its Rust field names
//! (`mirror!`), `Vec2` as `[x, y]`, `Seat` as an int, a field-less enum as its
//! snake_case name (`Named`), and a data-carrying enum as a dict whose `"type"` is the
//! snake_case variant name, tuple-variant payloads named for their meaning. Every
//! `f32` goes out through `num`.

pub(crate) mod arena;
pub(crate) mod catalog;
pub(crate) mod command;
pub(crate) mod observation;
pub(crate) mod practice;
pub(crate) mod snapshot;

use moba_core::abilities::{AmountKind, ScalingStat, Summoner, Targeting};
use moba_core::champions::ChampionKind;
use moba_core::events::Event;
use moba_core::items::{ItemId, ItemSlot};
use moba_core::map::{CampKind, MapData, Objective, StructureKind, TowerTier};
use moba_core::orders::{PingKind, WardKind};
use moba_core::stats::{StatMods, Stats};
use moba_core::unit::{MinionKind, MonsterKind};
use moba_core::{
    EndReason, Lane, Outcome, Reject, Role, Seat, Slot, TICKS_PER_SEC, Team, Tick, UnitId, Vec2,
};
use pyo3::prelude::*;
use pythonize::pythonize;
use serde::{Serialize, Serializer};

/// `value` as plain Python data.
pub(crate) fn to_python<'py>(
    py: Python<'py>,
    value: &impl Serialize,
) -> PyResult<Bound<'py, PyAny>> {
    Ok(pythonize(py, value)?)
}

/// An engine `f32` as Python reads it: the `f64` nearest its shortest round-trip
/// decimal, so `0.05f32` reads `0.05`, not `0.05000000074505806`. Narrowing the result
/// gives `x` back (checked, falling back to the exact widening), so a command read
/// from the command log replays exactly.
pub(crate) fn num(x: f32) -> f64 {
    let shortest: f64 = x.to_string().parse().unwrap_or(f64::from(x));
    if shortest as f32 == x {
        shortest
    } else {
        f64::from(x)
    }
}

/// Game time at `tick` in seconds, worked out in `f64` so that tick 1 reads exactly
/// 0.05 (`Game::game_secs` is the `f32` nearest it).
pub(crate) fn game_secs(tick: Tick) -> f64 {
    f64::from(tick) / f64::from(TICKS_PER_SEC)
}

/// An array as a Python list (serde would make it a tuple).
pub(crate) struct List<T, const N: usize>(pub [T; N]);

impl<T: Serialize, const N: usize> Serialize for List<T, N> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(&self.0)
    }
}

/// A core value and the serde mirror it crosses to Python as. `map` gives camps their
/// names.
pub(crate) trait Wire {
    type Out: Serialize;
    fn wire(&self, map: &MapData) -> Self::Out;
}

/// `$wire`, the serde mirror of the core struct `$core`: the same fields under the same
/// names, each crossing as its `Wire` impl says. `$core` is destructured, so a field
/// added to it fails to compile here until it is listed.
macro_rules! mirror {
    ($core:ident => $wire:ident { $($field:ident: $ty:ty),+ $(,)? }) => {
        #[derive(::serde::Serialize)]
        pub(crate) struct $wire {
            $($field: <$ty as $crate::wire::Wire>::Out),+
        }

        impl $crate::wire::Wire for $core {
            type Out = $wire;
            fn wire(&self, map: &::moba_core::map::MapData) -> $wire {
                let $core { $($field),+ } = self;
                $wire { $($field: $crate::wire::Wire::wire($field, map)),+ }
            }
        }
    };
}
pub(crate) use mirror;

macro_rules! as_is {
    ($($ty:ty),+) => {$(
        impl Wire for $ty {
            type Out = $ty;
            fn wire(&self, _: &MapData) -> $ty {
                *self
            }
        }
    )+};
}
as_is!(bool, u8, u16, u32, u64);

impl Wire for f32 {
    type Out = f64;
    fn wire(&self, _: &MapData) -> f64 {
        num(*self)
    }
}

impl Wire for String {
    type Out = String;
    fn wire(&self, _: &MapData) -> String {
        self.clone()
    }
}

impl Wire for Vec2 {
    type Out = List<f64, 2>;
    fn wire(&self, _: &MapData) -> List<f64, 2> {
        List([num(self.x), num(self.y)])
    }
}

impl Wire for Seat {
    type Out = u8;
    fn wire(&self, _: &MapData) -> u8 {
        self.0
    }
}

impl Wire for UnitId {
    type Out = u32;
    fn wire(&self, _: &MapData) -> u32 {
        self.0
    }
}

impl<T: Wire> Wire for Option<T> {
    type Out = Option<T::Out>;
    fn wire(&self, map: &MapData) -> Option<T::Out> {
        self.as_ref().map(|v| v.wire(map))
    }
}

impl<T: Wire> Wire for [T] {
    type Out = Vec<T::Out>;
    fn wire(&self, map: &MapData) -> Vec<T::Out> {
        self.iter().map(|v| v.wire(map)).collect()
    }
}

impl<T: Wire> Wire for Vec<T> {
    type Out = Vec<T::Out>;
    fn wire(&self, map: &MapData) -> Vec<T::Out> {
        self.as_slice().wire(map)
    }
}

impl<T: Wire, const N: usize> Wire for [T; N] {
    type Out = List<T::Out, N>;
    fn wire(&self, map: &MapData) -> List<T::Out, N> {
        List(self.each_ref().map(|v| v.wire(map)))
    }
}

/// A field-less core enum, which crosses as its name.
pub(crate) trait Named: Sized + Copy {
    /// Every variant's name, in declaration order.
    const NAMES: &'static [&'static str];
    fn name(self) -> &'static str;
    fn from_name(name: &str) -> Option<Self>;
}

/// Implements `Named` and `Wire` for field-less enums, each from one list of its
/// variants and their names. The `match` in `name` is exhaustive, so a variant added
/// to an enum fails to compile here until it is named.
macro_rules! named {
    ($($ty:ident { $($variant:ident => $name:literal),+ $(,)? })+) => {$(
        impl Named for $ty {
            const NAMES: &'static [&'static str] = &[$($name),+];
            fn name(self) -> &'static str {
                match self {
                    $($ty::$variant => $name),+
                }
            }
            fn from_name(name: &str) -> Option<$ty> {
                match name {
                    $($name => Some($ty::$variant),)+
                    _ => None,
                }
            }
        }

        impl Wire for $ty {
            type Out = &'static str;
            fn wire(&self, _: &MapData) -> &'static str {
                self.name()
            }
        }
    )+};
}

named! {
    AmountKind {
        Physical => "physical", BonusPhysical => "bonus_physical", Magic => "magic",
        TrueDamage => "true_damage", Healing => "healing", Shield => "shield",
    }
    ScalingStat {
        AttackDamage => "attack_damage", AbilityPower => "ability_power",
        MaxHealth => "max_health", LevelsGained => "levels_gained",
    }
    Team { Blue => "blue", Red => "red" }
    Lane { Top => "top", Mid => "mid", Bot => "bot" }
    Role { Top => "top", Jungle => "jungle", Mid => "mid", Bot => "bot", Support => "support" }
    Slot { Q => "Q", W => "W", E => "E", R => "R" }
    ChampionKind {
        Gravel => "gravel",
        Thorn => "thorn",
        Vesper => "vesper",
        Quill => "quill",
        Mender => "mender",
    }
    MinionKind { Melee => "melee", Caster => "caster", Siege => "siege", Super => "super" }
    MonsterKind {
        HasteGuardian => "haste_guardian",
        FuryGuardian => "fury_guardian",
        Bat => "bat",
        Golem => "golem",
        Boar => "boar",
        Lizard => "lizard",
        Ember => "ember",
        Titan => "titan",
    }
    WardKind { Stealth => "stealth", Sentry => "sentry" }
    PingKind {
        Danger => "danger",
        OnMyWay => "on_my_way",
        Assist => "assist",
        Objective => "objective",
    }
    Objective { Ember => "ember", Titan => "titan" }
    TowerTier { Outer => "outer", Inner => "inner", Base => "base" }
    CampKind {
        Haste => "haste",
        Fury => "fury",
        Bats => "bats",
        Golem => "golem",
        Boars => "boars",
        Lizards => "lizards",
    }
    Targeting {
        SelfCast => "self_cast",
        EnemyUnit => "enemy_unit",
        EnemyChampion => "enemy_champion",
        AllyChampion => "ally_champion",
        OtherAllyChampion => "other_ally_champion",
        Point => "point",
    }
    Summoner { Flash => "flash", Smite => "smite", Heal => "heal" }
    EndReason { CoreDestroyed => "core_destroyed", TimeCap => "time_cap" }
    ItemId {
        IronBlade => "iron_blade",
        ApprenticeTome => "apprentice_tome",
        QuickDagger => "quick_dagger",
        PaddedVest => "padded_vest",
        WovenCloak => "woven_cloak",
        VitalityGem => "vitality_gem",
        ManaCrystal => "mana_crystal",
        Boots => "boots",
        Warcleaver => "warcleaver",
        Stormbow => "stormbow",
        ArchmageStaff => "archmage_staff",
        FocusOrb => "focus_orb",
        BastionPlate => "bastion_plate",
        NullMantle => "null_mantle",
        SpiritCharm => "spirit_charm",
        HealthPotion => "health_potion",
        SentryWard => "sentry_ward",
        ForgeHammer => "forge_hammer",
        GaleKnife => "gale_knife",
        SunCodex => "sun_codex",
        MoonChalice => "moon_chalice",
        StoneGuard => "stone_guard",
        VeilHood => "veil_hood",
        RainBell => "rain_bell",
        WindString => "wind_string",
        GlassDial => "glass_dial",
        RuneMail => "rune_mail",
        AshPike => "ash_pike",
        TempestEdge => "tempest_edge",
        DawnSplitter => "dawn_splitter",
        FrostLens => "frost_lens",
        NightBloom => "night_bloom",
        SparkNeedle => "spark_needle",
        Ironroot => "ironroot",
        TideBeacon => "tide_beacon",
        BloodBanner => "blood_banner",
    }
    Reject {
        Dead => "dead",
        Disabled => "disabled",
        InvalidTarget => "invalid_target",
        NotVisible => "not_visible",
        OutOfRange => "out_of_range",
        OnCooldown => "on_cooldown",
        NotEnoughMana => "not_enough_mana",
        NotLearned => "not_learned",
        NoSkillPoint => "no_skill_point",
        CannotLevelYet => "cannot_level_yet",
        NotEnoughGold => "not_enough_gold",
        NotInShop => "not_in_shop",
        InventoryFull => "inventory_full",
        NotOwned => "not_owned",
        NoCharges => "no_charges",
        NotAvailable => "not_available",
        InvalidPoint => "invalid_point",
    }
}

mirror!(Stats => StatsW {
    max_hp: f32,
    hp_regen: f32,
    max_mana: f32,
    mana_regen: f32,
    ad: f32,
    ap: f32,
    armor: f32,
    mr: f32,
    attack_speed: f32,
    attack_range: f32,
    move_speed: f32,
    ability_haste: f32,
});

mirror!(StatMods => StatModsW {
    flat: Stats,
    attack_speed_pct: f32,
    move_speed_pct: f32,
    mana_regen_pct: f32,
    damage_dealt_pct: f32,
    damage_taken_pct: f32,
});

mirror!(Outcome => OutcomeW { winner: Option<Team>, reason: EndReason, tick: Tick });

/// An inventory slot: `{"item": "<snake_case ItemId>", "count": n}`.
#[derive(Serialize)]
pub(crate) struct ItemSlotW {
    item: &'static str,
    count: u8,
}

impl Wire for ItemSlot {
    type Out = ItemSlotW;
    fn wire(&self, _: &MapData) -> ItemSlotW {
        let ItemSlot { id, count } = *self;
        ItemSlotW {
            item: id.name(),
            count,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum StructureKindW {
    Tower {
        lane: &'static str,
        tier: &'static str,
    },
    CoreTower {
        index: u8,
    },
    Barracks {
        lane: &'static str,
    },
    Core,
}

impl Wire for StructureKind {
    type Out = StructureKindW;
    fn wire(&self, _: &MapData) -> StructureKindW {
        match *self {
            StructureKind::Tower { lane, tier } => StructureKindW::Tower {
                lane: lane.name(),
                tier: tier.name(),
            },
            StructureKind::CoreTower { index } => StructureKindW::CoreTower { index },
            StructureKind::Barracks { lane } => StructureKindW::Barracks { lane: lane.name() },
            StructureKind::Core => StructureKindW::Core,
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum EventW {
    ChampionKilled {
        victim: u8,
        killer: Option<u8>,
        assists: Vec<u8>,
    },
    StructureDestroyed {
        team: &'static str,
        kind: StructureKindW,
        by: Option<u8>,
    },
    ObjectiveSpawned {
        objective: &'static str,
    },
    ObjectiveKilled {
        objective: &'static str,
        team: &'static str,
        by: Option<u8>,
    },
    BarracksRespawned {
        team: &'static str,
        lane: &'static str,
    },
    GameOver {
        outcome: OutcomeW,
    },
}

impl Wire for Event {
    type Out = EventW;
    fn wire(&self, map: &MapData) -> EventW {
        match self {
            Event::ChampionKilled {
                victim,
                killer,
                assists,
            } => EventW::ChampionKilled {
                victim: victim.0,
                killer: killer.wire(map),
                assists: assists.wire(map),
            },
            Event::StructureDestroyed { team, kind, by } => EventW::StructureDestroyed {
                team: team.name(),
                kind: kind.wire(map),
                by: by.wire(map),
            },
            Event::ObjectiveSpawned(objective) => EventW::ObjectiveSpawned {
                objective: objective.name(),
            },
            Event::ObjectiveKilled {
                objective,
                team,
                by,
            } => EventW::ObjectiveKilled {
                objective: objective.name(),
                team: team.name(),
                by: by.wire(map),
            },
            Event::BarracksRespawned { team, lane } => EventW::BarracksRespawned {
                team: team.name(),
                lane: lane.name(),
            },
            Event::GameOver(outcome) => EventW::GameOver {
                outcome: outcome.wire(map),
            },
        }
    }
}

/// An event with the tick it happened on: `{"tick", "event"}`.
#[derive(Serialize)]
pub(crate) struct TimedEventW {
    tick: Tick,
    event: EventW,
}

impl Wire for (Tick, Event) {
    type Out = TimedEventW;
    fn wire(&self, map: &MapData) -> TimedEventW {
        let (tick, event) = self;
        TimedEventW {
            tick: *tick,
            event: event.wire(map),
        }
    }
}
