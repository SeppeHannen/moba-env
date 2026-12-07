//! `Engine.catalog`: the match's fixed data (seats, map, champions, summoner spells,
//! items) under the names commands use, with each ability's and summoner spell's text
//! from `kit_text`.

use super::{List, Named, StatModsW, StatsW, Wire, mirror};
use moba_core::abilities::{Summoner, rank_count};
use moba_core::champions::{ChampionKind, default_level_order};
use moba_core::items::SHOP;
use moba_core::kit_text::{ability_text, summoner_text};
use moba_core::map::{
    LANDMARK_ALIASES, Landmark, MAP_SIZE, MAP_VERSION, MapData, Objective, camp_name,
};
use moba_core::{Game, Role, Seat, Slot, TICKS_PER_SEC, Team, Vec2};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(crate) struct Catalog {
    balance_version: u32,
    map_version: u32,
    ticks_per_sec: u32,
    map_size: f64,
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
        balance_version: balance.version,
        map_version: MAP_VERSION,
        ticks_per_sec: TICKS_PER_SEC,
        map_size: MAP_SIZE.wire(map),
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
                    name: def.name,
                    cost: def.cost.wire(map),
                    max_stack: def.max_stack,
                    mods: def.mods.wire(map),
                }
            })
            .collect(),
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
            text: ability_text(balance, kind, slot),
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
