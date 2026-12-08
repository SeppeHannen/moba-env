//! Snapshots and match stats, for recording and replays. Unlike observations these
//! read `Game` directly and are omniscient, with internal unit ids: no agent reads
//! them.

use super::{List, Named, StructureKindW, Wire, game_secs, mirror, num};
use moba_core::economy::xp_to_next;
use moba_core::events::Event;
use moba_core::map::{MapData, Objective};
use moba_core::observe::ObjectiveView;
use moba_core::unit::{ChampionLog, Unit, UnitKind};
use moba_core::{Game, Seat, Team, TeamStats, Tick};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Snapshot {
    tick: Tick,
    game_secs: f64,
    /// `Game::state_hash`.
    hash: u64,
    /// Every unit, dead ones included, in id order.
    units: Vec<UnitSnapshot>,
    /// `team_stats`.
    teams: List<TeamStatsW, 2>,
    /// As observations show them: Ember, then Titan.
    objectives: Vec<<ObjectiveView as Wire>::Out>,
}

/// A unit, with its position and HP rounded to a tenth to keep replays small.
#[derive(Serialize)]
struct UnitSnapshot {
    id: u32,
    #[serde(flatten)]
    kind: KindSnapshot,
    team: Option<&'static str>,
    pos: List<f64, 2>,
    hp: f64,
    max_hp: f64,
    alive: bool,
}

/// `"kind"` and what that kind of unit adds.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum KindSnapshot {
    Champion {
        seat: u8,
        champion: &'static str,
        level: u8,
    },
    Minion {
        minion: &'static str,
        lane: &'static str,
    },
    Structure {
        structure: StructureKindW,
    },
    Monster {
        monster: &'static str,
    },
    Ward {
        ward: &'static str,
        owner: u8,
    },
}

pub(crate) fn snapshot(game: &Game) -> Snapshot {
    let map = &game.map;
    Snapshot {
        tick: game.tick,
        game_secs: game_secs(game.tick),
        hash: game.state_hash(),
        units: game.units.iter().map(|u| unit(u, map)).collect(),
        teams: team_stats(game),
        objectives: [Objective::Ember, Objective::Titan]
            .map(|o| game.objective_view(o).wire(map))
            .into(),
    }
}

fn unit(u: &Unit, map: &MapData) -> UnitSnapshot {
    let kind = match &u.kind {
        UnitKind::Champion(c) => KindSnapshot::Champion {
            seat: c.seat.0,
            champion: c.champ.name(),
            level: c.level,
        },
        UnitKind::Minion(m) => KindSnapshot::Minion {
            minion: m.kind.name(),
            lane: m.lane.name(),
        },
        UnitKind::Structure(s) => KindSnapshot::Structure {
            structure: s.kind.wire(map),
        },
        UnitKind::Monster(m) => KindSnapshot::Monster {
            monster: m.kind.name(),
        },
        UnitKind::Ward(w) => KindSnapshot::Ward {
            ward: w.kind.name(),
            owner: w.owner.0,
        },
    };
    UnitSnapshot {
        id: u.id.0,
        kind,
        team: u.team.map(Team::name),
        pos: List([tenth(u.pos.x), tenth(u.pos.y)]),
        hp: tenth(u.hp),
        max_hp: tenth(u.stats.max_hp),
        alive: u.alive,
    }
}

/// `x` rounded to a tenth, as the `f64` nearest that decimal (`12.3`, not
/// `12.300000190734863`).
fn tenth(x: f32) -> f64 {
    (f64::from(x) * 10.0).round() / 10.0
}

/// One team's totals: `TeamStats`, the experience its champions have gained, and its
/// Titan kills.
#[derive(Serialize)]
pub(crate) struct TeamStatsW {
    gold_earned: f64,
    xp: f64,
    kills: u32,
    structures_destroyed: u32,
    ember_stacks: u8,
    titans: u32,
}

/// Blue's totals, then Red's.
pub(crate) fn team_stats(game: &Game) -> List<TeamStatsW, 2> {
    List(Team::ALL.map(|team| {
        let TeamStats {
            gold_earned,
            structures_destroyed,
            kills,
            ember_stacks,
        } = game.teams[team.index()];
        let champions = Seat::ALL.into_iter().filter(|s| s.team() == team);
        let titan = |e: &Event| {
            matches!(e, Event::ObjectiveKilled { objective: Objective::Titan, team: t, .. } if *t == team)
        };
        TeamStatsW {
            gold_earned: num(gold_earned),
            xp: num(champions.map(|s| xp_gained(game, s)).sum()),
            kills,
            structures_destroyed,
            ember_stacks,
            titans: count(game, titan),
        }
    }))
}

/// The experience the champion in `seat` has gained: what each of its levels took,
/// and its progress toward the next.
fn xp_gained(game: &Game, seat: Seat) -> f32 {
    let champion = game.champion_state(seat);
    let economy = &game.balance().economy;
    let levels: f32 = (1..champion.level)
        .map(|level| xp_to_next(economy, level))
        .sum();
    levels + champion.xp
}

mirror!(ChampionLog => ChampionLogW {
    kills: u16,
    deaths: u16,
    assists: u16,
    minion_kills: u16,
    monster_kills: u16,
    damage_to_champions: f32,
    gold_earned: f32,
});

/// One seat's `ChampionLog`, its epic objective kills, and the commands issued for it
/// from every source and how many of those were rejected.
#[derive(Serialize)]
pub(crate) struct SeatStatsW {
    #[serde(flatten)]
    log: ChampionLogW,
    objectives: u32,
    commands_issued: u64,
    commands_rejected: u64,
}

/// Seats 0 to 9, in order; `issued` and `rejected` are indexed by seat.
pub(crate) fn seat_stats(
    game: &Game,
    issued: &[u64; Seat::ALL.len()],
    rejected: &[u64; Seat::ALL.len()],
) -> Vec<SeatStatsW> {
    let map = &game.map;
    Seat::ALL
        .into_iter()
        .map(|seat| {
            let credited =
                |e: &Event| matches!(e, Event::ObjectiveKilled { by: Some(by), .. } if *by == seat);
            let i = usize::from(seat.0);
            SeatStatsW {
                log: game.champion_state(seat).log.wire(map),
                objectives: count(game, credited),
                commands_issued: issued[i],
                commands_rejected: rejected[i],
            }
        })
        .collect()
}

/// How many events of the match so far are `which`.
fn count(game: &Game, which: impl Fn(&Event) -> bool) -> u32 {
    let n = game.events.iter().filter(|(_, e)| which(e)).count();
    u32::try_from(n).unwrap_or(u32::MAX)
}
