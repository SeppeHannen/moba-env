//! `Engine.catalog`: the match's fixed data (seats, map, champions, summoner spells,
//! items, and the numbers the rules quote) under the names commands use, with each
//! ability's and summoner spell's text from `kit_text`.

use super::{List, Named, StatModsW, StatsW, Wire, mirror};
use moba_core::abilities::{Summoner, max_rank, rank_count};
use moba_core::balance::VisionBalance;
use moba_core::champions::{ChampionKind, default_level_order};
use moba_core::economy::{MAX_LEVEL, xp_to_next};
use moba_core::items::{SHOP, SLOTS};
use moba_core::kit_text::{ability_description, summoner_text};
use moba_core::map::{
    LANDMARK_ALIASES, Landmark, MAP_SIZE, MAP_VERSION, MapData, Objective, camp_name,
};
use moba_core::stats::{HASTE_SCALE, RESIST_SCALE};
use moba_core::unit::{MinionKind, MonsterKind};
use moba_core::{Game, RULES_VERSION, Role, Seat, Slot, TICKS_PER_SEC, Team, Vec2};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(crate) struct Catalog {
    rules_version: u32,
    balance_version: u32,
    map_version: u32,
    ticks_per_sec: u32,
    map_size: f64,
    /// This match's time cap in game seconds.
    max_game_secs: u32,
    seats: Vec<SeatEntry>,
    landmarks: Vec<LandmarkW>,
    /// Each alias and the landmark name it stands for.
    landmark_aliases: BTreeMap<&'static str, &'static str>,
    camps: Vec<CampEntry>,
    objectives: Vec<ObjectiveEntry>,
    fountains: Vec<FountainEntry>,
    champions: Vec<ChampionEntry>,
    summoners: Vec<SummonerEntry>,
    items: Vec<ItemEntry>,
    rules: Rules,
}

/// The numbers the rules quote, read from `Balance`, the engine's fixed rules, and the
/// map, grouped as `Balance` groups them and under its field names where it has them.
#[derive(Serialize)]
struct Rules {
    combat: CombatRules,
    levels: LevelRules,
    structures: StructureRules,
    minions: MinionRules,
    economy: EconomyRules,
    shop: ShopRules,
    vision: VisionW,
    jungle: JungleRules,
    controller: ControllerRules,
}

#[derive(Serialize)]
struct CombatRules {
    resist_scale: f64,
    haste_scale: f64,
}

#[derive(Serialize)]
struct LevelRules {
    max_level: u8,
    /// Experience to go from level `i + 1` to `i + 2`, for `i` from 0.
    xp_to_next: Vec<f64>,
    /// For Q, W, E, and R, the level each rank first needs, from rank 1.
    rank_levels: List<Vec<u8>, 4>,
}

#[derive(Serialize)]
struct StructureRules {
    tower_range: f64,
    core_tower_range: f64,
    tower_aggro_secs: f64,
    tower_ramp_step: f64,
    tower_ramp_max: u8,
    barracks_respawn_secs: f64,
    fountain_radius: f64,
    fountain_regen_frac: f64,
    fountain_dps: f64,
}

#[derive(Serialize)]
struct MinionRules {
    first_wave_secs: f64,
    wave_interval_secs: f64,
    melee_per_wave: u32,
    casters_per_wave: u32,
    siege_early_every: u32,
    siege_late_every: u32,
    siege_late_start_secs: f64,
    aggro_window_secs: f64,
}

#[derive(Serialize)]
struct EconomyRules {
    starting_gold: f64,
    passive_gold_per_sec: f64,
    passive_gold_start_secs: f64,
    /// By minion kind name.
    minion_gold: BTreeMap<&'static str, f64>,
    kill_gold: f64,
    assist_pool: f64,
    tower_gold_each: f64,
    barracks_gold_each: f64,
    xp_share_radius: f64,
    xp_share_factor: f64,
    respawn_base_secs: f64,
    respawn_per_level_secs: f64,
    respawn_late_start_mins: f64,
    respawn_late_per_min: f64,
}

#[derive(Serialize)]
struct ShopRules {
    item_slots: usize,
    sell_refund_frac: f64,
    potion_heal: f64,
    potion_secs: f64,
}

mirror!(VisionBalance => VisionW {
    champion_sight: f32,
    minion_sight: f32,
    tower_sight: f32,
    stealth_ward_sight: f32,
    sentry_ward_sight: f32,
    ward_hp: f32,
    stealth_ward_secs: f32,
    ward_charges: u8,
    ward_recharge_secs: f32,
    ward_place_range: f32,
    max_stealth_wards: u8,
    max_sentry_wards: u8,
    reveal_secs: f32,
    lose_target_secs: f32,
});

#[derive(Serialize)]
struct JungleRules {
    camp_first_spawn_secs: f64,
    small_camp_respawn_secs: f64,
    buff_camp_respawn_secs: f64,
    leash_range: f64,
    camp_buff_secs: f64,
    haste_ability_haste: f64,
    haste_mana_regen_pct: f64,
    fury_burn_dps: f64,
    fury_effect_secs: f64,
    fury_slow: f64,
    ember_first_spawn_secs: f64,
    ember_respawn_secs: f64,
    ember_max_stacks: u8,
    ember_damage_per_stack: f64,
    /// Paid to each member of the killing team.
    ember_gold: f64,
    /// Experience paid to each member of the killing team.
    ember_xp: f64,
    titan_first_spawn_secs: f64,
    titan_respawn_secs: f64,
    /// Paid to each member of the killing team.
    titan_gold: f64,
    /// Experience paid to each member of the killing team.
    titan_xp: f64,
    titan_blessing_secs: f64,
    titan_ad: f64,
    titan_ap: f64,
    titan_recall_factor: f64,
    titan_aura_range: f64,
    titan_minion_damage_dealt_pct: f64,
    titan_minion_damage_taken_pct: f64,
}

#[derive(Serialize)]
struct ControllerRules {
    attack_move_radius: f64,
    recall_secs: f64,
}

#[derive(Serialize)]
struct SeatEntry {
    seat: u8,
    team: &'static str,
    role: &'static str,
    champion: &'static str,
}

mirror!(Landmark => LandmarkW { name: String, pos: Vec2 });

#[derive(Serialize)]
struct CampEntry {
    name: String,
    kind: &'static str,
    /// The team whose jungle it is in.
    side: &'static str,
    pos: List<f64, 2>,
}

#[derive(Serialize)]
struct ObjectiveEntry {
    name: &'static str,
    pos: List<f64, 2>,
}

#[derive(Serialize)]
struct FountainEntry {
    team: &'static str,
    pos: List<f64, 2>,
}

#[derive(Serialize)]
struct ChampionEntry {
    name: &'static str,
    role: &'static str,
    ranged: bool,
    /// Level 1 stats.
    base: StatsW,
    /// Added per level after the first.
    growth: StatsW,
    /// The ability each skill point goes to, from level 1 to 18.
    level_order: List<&'static str, 18>,
    abilities: Vec<AbilityEntry>,
    /// The summoner spell beside Flash.
    summoner: &'static str,
}

#[derive(Serialize)]
struct AbilityEntry {
    slot: &'static str,
    name: &'static str,
    targeting: &'static str,
    range: f64,
    /// Seconds by rank, before ability haste.
    cooldown: Vec<f64>,
    /// By rank.
    mana: Vec<f64>,
    text: String,
}

#[derive(Serialize)]
struct SummonerEntry {
    name: &'static str,
    text: String,
    /// Seconds; ability haste does not shorten it.
    cooldown: f64,
}

#[derive(Serialize)]
struct ItemEntry {
    components: Vec<&'static str>,
    id: &'static str,
    name: &'static str,
    cost: f64,
    max_stack: u8,
    /// What owning one gives.
    mods: StatModsW,
}

pub(crate) fn catalog(game: &Game) -> Catalog {
    let map = &game.map;
    let balance = game.balance();
    Catalog {
        rules_version: RULES_VERSION,
        balance_version: balance.version,
        map_version: MAP_VERSION,
        ticks_per_sec: TICKS_PER_SEC,
        map_size: MAP_SIZE.wire(map),
        max_game_secs: game.config.max_game_secs,
        seats: (Seat::ALL.iter())
            .map(|&seat| SeatEntry {
                seat: seat.0,
                team: seat.team().name(),
                role: seat.role().name(),
                champion: game.champion_state(seat).champ.name(),
            })
            .collect(),
        landmarks: map.landmarks.wire(map),
        landmark_aliases: LANDMARK_ALIASES.into_iter().collect(),
        camps: (map.camps.iter())
            .map(|c| CampEntry {
                name: camp_name(c),
                kind: c.kind.name(),
                side: c.side.name(),
                pos: c.pos.wire(map),
            })
            .collect(),
        objectives: [Objective::Ember, Objective::Titan]
            .map(|o| ObjectiveEntry {
                name: o.name(),
                pos: map.pit(o).wire(map),
            })
            .into(),
        fountains: Team::ALL
            .map(|team| FountainEntry {
                team: team.name(),
                pos: map.fountains[team.index()].wire(map),
            })
            .into(),
        champions: Role::ALL.map(|role| champion(game, role)).into(),
        summoners: [Summoner::Flash, Summoner::Smite, Summoner::Heal]
            .map(|spell| SummonerEntry {
                name: spell.name(),
                text: summoner_text(balance, spell),
                cooldown: spell.cooldown_secs(&balance.summoners).wire(map),
            })
            .into(),
        items: (SHOP.iter())
            .map(|&id| {
                let def = balance.item(id);
                ItemEntry {
                    id: id.name(),
                    components: id.components().iter().map(|item| item.name()).collect(),
                    name: def.name,
                    cost: def.cost.wire(map),
                    max_stack: def.max_stack,
                    mods: def.mods.wire(map),
                }
            })
            .collect(),
        rules: rules(game),
    }
}

fn rules(game: &Game) -> Rules {
    let map = &game.map;
    let b = game.balance();
    let (s, m, e, j) = (&b.structures, &b.minions, &b.economy, &b.jungle);
    let n = |x: f32| x.wire(map);
    let rank_levels = |slot: Slot| -> Vec<u8> {
        (1..=rank_count(slot))
            .map(|rank| (1..=MAX_LEVEL).find(|&l| max_rank(slot, l) >= rank))
            .map(|level| level.expect("every rank is reached by MAX_LEVEL"))
            .collect()
    };
    Rules {
        combat: CombatRules {
            resist_scale: n(RESIST_SCALE),
            haste_scale: n(HASTE_SCALE),
        },
        levels: LevelRules {
            max_level: MAX_LEVEL,
            xp_to_next: (1..MAX_LEVEL).map(|l| n(xp_to_next(e, l))).collect(),
            rank_levels: List([Slot::Q, Slot::W, Slot::E, Slot::R].map(rank_levels)),
        },
        structures: StructureRules {
            tower_range: n(s.tower.attack_range),
            core_tower_range: n(s.core_tower.attack_range),
            tower_aggro_secs: n(s.tower_aggro_secs),
            tower_ramp_step: n(s.tower_ramp_step),
            tower_ramp_max: s.tower_ramp_max,
            barracks_respawn_secs: n(s.barracks_respawn_secs),
            fountain_radius: n(map.fountain_radius),
            fountain_regen_frac: n(s.fountain_regen_frac),
            fountain_dps: n(s.fountain_dps),
        },
        minions: MinionRules {
            first_wave_secs: n(m.first_wave_secs),
            wave_interval_secs: n(m.wave_interval_secs),
            melee_per_wave: m.melee_per_wave,
            casters_per_wave: m.casters_per_wave,
            siege_early_every: m.siege_early_every,
            siege_late_every: m.siege_late_every,
            siege_late_start_secs: n(m.siege_late_start_secs),
            aggro_window_secs: n(m.aggro_window_secs),
        },
        economy: EconomyRules {
            starting_gold: n(e.starting_gold),
            passive_gold_per_sec: n(e.passive_gold_per_sec),
            passive_gold_start_secs: n(e.passive_gold_start_secs),
            minion_gold: (MinionKind::ALL.iter())
                .map(|&kind| (kind.name(), n(e.minion_gold[kind.index()])))
                .collect(),
            kill_gold: n(e.kill_gold),
            assist_pool: n(e.assist_pool),
            tower_gold_each: n(e.tower_gold_each),
            barracks_gold_each: n(e.barracks_gold_each),
            xp_share_radius: n(e.xp_share_radius),
            xp_share_factor: n(e.xp_share_factor),
            respawn_base_secs: n(e.respawn_base_secs),
            respawn_per_level_secs: n(e.respawn_per_level_secs),
            respawn_late_start_mins: n(e.respawn_late_start_mins),
            respawn_late_per_min: n(e.respawn_late_per_min),
        },
        shop: ShopRules {
            item_slots: SLOTS,
            sell_refund_frac: n(b.shop.sell_refund_frac),
            potion_heal: n(b.shop.potion_heal),
            potion_secs: n(b.shop.potion_secs),
        },
        vision: b.vision.wire(map),
        jungle: JungleRules {
            camp_first_spawn_secs: n(j.camp_first_spawn_secs),
            small_camp_respawn_secs: n(j.small_camp_respawn_secs),
            buff_camp_respawn_secs: n(j.buff_camp_respawn_secs),
            leash_range: n(j.leash_range),
            camp_buff_secs: n(j.camp_buff_secs),
            haste_ability_haste: n(j.haste_ability_haste),
            haste_mana_regen_pct: n(j.haste_mana_regen_pct),
            fury_burn_dps: n(j.fury_burn_dps),
            fury_effect_secs: n(j.fury_effect_secs),
            fury_slow: n(j.fury_slow),
            ember_first_spawn_secs: n(j.ember_first_spawn_secs),
            ember_respawn_secs: n(j.ember_respawn_secs),
            ember_max_stacks: j.ember_max_stacks,
            ember_damage_per_stack: n(j.ember_damage_per_stack),
            ember_gold: n(j.monster(MonsterKind::Ember).gold),
            ember_xp: n(j.monster(MonsterKind::Ember).xp),
            titan_first_spawn_secs: n(j.titan_first_spawn_secs),
            titan_respawn_secs: n(j.titan_respawn_secs),
            titan_gold: n(j.monster(MonsterKind::Titan).gold),
            titan_xp: n(j.monster(MonsterKind::Titan).xp),
            titan_blessing_secs: n(j.titan_blessing_secs),
            titan_ad: n(j.titan_ad),
            titan_ap: n(j.titan_ap),
            titan_recall_factor: n(j.titan_recall_factor),
            titan_aura_range: n(j.titan_aura_range),
            titan_minion_damage_dealt_pct: n(j.titan_minion_damage_dealt_pct),
            titan_minion_damage_taken_pct: n(j.titan_minion_damage_taken_pct),
        },
        controller: ControllerRules {
            attack_move_radius: n(b.controller.attack_move_radius),
            recall_secs: n(b.controller.recall_secs),
        },
    }
}

/// The champion `role` plays, with its kit.
fn champion(game: &Game, role: Role) -> ChampionEntry {
    let map: &MapData = &game.map;
    let balance = game.balance();
    let kind = ChampionKind::for_role(role);
    let def = balance.champion(kind);
    let ability = |slot: Slot| {
        let a = &def.abilities[slot.index()];
        let ranks = usize::from(rank_count(slot));
        AbilityEntry {
            slot: slot.name(),
            name: a.name,
            targeting: a.targeting.name(),
            range: a.range.wire(map),
            cooldown: a.cooldown[..ranks].wire(map),
            mana: a.mana[..ranks].wire(map),
            text: ability_description(balance, kind, slot, game.config.player_controls),
        }
    };
    ChampionEntry {
        name: kind.name(),
        role: role.name(),
        ranged: def.ranged,
        base: def.base.wire(map),
        growth: def.growth.wire(map),
        level_order: default_level_order(kind).wire(map),
        abilities: [Slot::Q, Slot::W, Slot::E, Slot::R].map(ability).into(),
        summoner: Summoner::for_role(role).name(),
    }
}
