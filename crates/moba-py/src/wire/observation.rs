//! Observations on the wire: `SeatObservation` and its views, field for field, with
//! the seat's team and role added. Unit ids are the team's observed ids, as
//! `Game::observe` gives them; nothing here reads the game beyond the observation.

use super::{Named, StatModsW, TimedEventW, Wire, game_secs, mirror};
use moba_core::Tick;
use moba_core::champions::ChampionKind;
use moba_core::game::Ping;
use moba_core::items::ItemSlot;
use moba_core::map::{MapData, Objective, StructureKind};
use moba_core::observe::{
    AllyView, EnemyChampionView, ObjectiveView, ScoreView, SeatObservation, SelfView, StatusView,
    StructureView, TeamScore, UnitView, UnitViewKind,
};
use moba_core::orders::{PingKind, StandingOrder};
use moba_core::stats::Stats;
use moba_core::unit::StatusKind;
use moba_core::{Seat, Team, UnitId, Vec2};
use serde::Serialize;

/// `Engine.observe`: what one seat sees.
#[derive(Serialize)]
pub(crate) struct Observation {
    seat: u8,
    team: &'static str,
    role: &'static str,
    tick: Tick,
    game_secs: f64,
    me: SelfViewW,
    allies: Vec<AllyViewW>,
    enemies: Vec<EnemyChampionViewW>,
    units: Vec<UnitViewW>,
    structures: Vec<StructureViewW>,
    objectives: Vec<ObjectiveViewW>,
    score: ScoreViewW,
    announcements: Vec<TimedEventW>,
    pings: Vec<PingW>,
}

pub(crate) fn observation(obs: &SeatObservation, map: &MapData) -> Observation {
    let SeatObservation {
        seat,
        tick,
        game_secs: _,
        me,
        allies,
        enemies,
        units,
        structures,
        objectives,
        score,
        announcements,
        pings,
    } = obs;
    Observation {
        seat: seat.0,
        team: seat.team().name(),
        role: seat.role().name(),
        tick: *tick,
        // From the tick, as `Engine.game_secs` is, so the two always agree.
        game_secs: game_secs(*tick),
        me: me.wire(map),
        allies: allies.wire(map),
        enemies: enemies.wire(map),
        units: units.wire(map),
        structures: structures.wire(map),
        objectives: objectives.wire(map),
        score: score.wire(map),
        announcements: announcements.wire(map),
        pings: pings.wire(map),
    }
}

mirror!(SelfView => SelfViewW {
    id: UnitId,
    champion: ChampionKind,
    pos: Vec2,
    hp: f32,
    mana: f32,
    stats: Stats,
    level: u8,
    xp: f32,
    skill_points: u8,
    ranks: [u8; 4],
    cooldowns_secs: [f32; 4],
    flash_cd_secs: f32,
    spell_cd_secs: f32,
    items: [Option<ItemSlot>; 6],
    gold: f32,
    ward_charges: u8,
    order: StandingOrder,
    statuses: Vec<StatusView>,
    recall_secs_left: Option<f32>,
    respawn_secs: Option<f32>,
    nearest_landmark: String,
});

mirror!(AllyView => AllyViewW {
    seat: Seat,
    id: UnitId,
    champion: ChampionKind,
    pos: Vec2,
    hp: f32,
    max_hp: f32,
    mana: f32,
    level: u8,
    items: [Option<ItemSlot>; 6],
    r_cd_secs: Option<f32>,
    flash_cd_secs: f32,
    spell_cd_secs: f32,
    respawn_secs: Option<f32>,
    nearest_landmark: String,
});

mirror!(EnemyChampionView => EnemyChampionViewW {
    seat: Seat,
    id: UnitId,
    champion: ChampionKind,
    pos: Vec2,
    hp: f32,
    max_hp: f32,
    mana: f32,
    level: u8,
    items: [Option<ItemSlot>; 6],
    statuses: Vec<StatusView>,
    nearest_landmark: String,
});

mirror!(StatusView => StatusViewW { kind: StatusKind, secs_left: f32 });

mirror!(UnitView => UnitViewW {
    id: UnitId,
    team: Option<Team>,
    kind: UnitViewKind,
    pos: Vec2,
    hp: f32,
    max_hp: f32,
});

mirror!(StructureView => StructureViewW {
    id: UnitId,
    team: Team,
    kind: StructureKind,
    pos: Vec2,
    hp: f32,
    max_hp: f32,
    alive: bool,
    vulnerable: bool,
    respawn_secs: Option<f32>,
});

mirror!(ObjectiveView => ObjectiveViewW {
    objective: Objective,
    alive: bool,
    respawn_secs: Option<f32>,
});

mirror!(ScoreView => ScoreViewW { teams: [TeamScore; 2], titan_blessing_secs: Option<f32> });

mirror!(TeamScore => TeamScoreW { kills: u32, structures_destroyed: u32, ember_stacks: u8 });

mirror!(Ping => PingW { seat: Seat, pos: Vec2, kind: PingKind, tick: Tick });

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum UnitViewKindW {
    Minion {
        minion: &'static str,
        lane: &'static str,
    },
    Monster {
        monster: &'static str,
    },
    Ward {
        ward: &'static str,
    },
}

impl Wire for UnitViewKind {
    type Out = UnitViewKindW;
    fn wire(&self, _: &MapData) -> UnitViewKindW {
        match *self {
            UnitViewKind::Minion(minion, lane) => UnitViewKindW::Minion {
                minion: minion.name(),
                lane: lane.name(),
            },
            UnitViewKind::Monster(monster) => UnitViewKindW::Monster {
                monster: monster.name(),
            },
            UnitViewKind::Ward(ward) => UnitViewKindW::Ward { ward: ward.name() },
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum StatusKindW {
    Slow {
        amount: f64,
    },
    Root,
    Stun,
    Airborne {
        duration: u32,
    },
    Shield {
        amount: f64,
    },
    Mods {
        mods: StatModsW,
    },
    Burn {
        dps: f64,
    },
    Revealed,
    HealOverTime {
        per_sec: f64,
    },
    HasteBuff {
        mods: StatModsW,
    },
    FuryBuff {
        burn_dps: f64,
        slow: f64,
        secs: f64,
    },
    TitanBlessing {
        mods: StatModsW,
    },
    EmpoweredAttack {
        bonus: f64,
        slow: f64,
        slow_secs: f64,
    },
}

impl Wire for StatusKind {
    type Out = StatusKindW;
    fn wire(&self, map: &MapData) -> StatusKindW {
        match self {
            StatusKind::Slow(amount) => StatusKindW::Slow {
                amount: amount.wire(map),
            },
            StatusKind::Root => StatusKindW::Root,
            StatusKind::Stun => StatusKindW::Stun,
            StatusKind::Airborne { duration } => StatusKindW::Airborne {
                duration: *duration,
            },
            StatusKind::Shield(amount) => StatusKindW::Shield {
                amount: amount.wire(map),
            },
            StatusKind::Mods(mods) => StatusKindW::Mods {
                mods: mods.wire(map),
            },
            StatusKind::Burn { dps } => StatusKindW::Burn { dps: dps.wire(map) },
            StatusKind::Revealed => StatusKindW::Revealed,
            StatusKind::HealOverTime { per_sec } => StatusKindW::HealOverTime {
                per_sec: per_sec.wire(map),
            },
            StatusKind::HasteBuff(mods) => StatusKindW::HasteBuff {
                mods: mods.wire(map),
            },
            StatusKind::FuryBuff {
                burn_dps,
                slow,
                secs,
            } => StatusKindW::FuryBuff {
                burn_dps: burn_dps.wire(map),
                slow: slow.wire(map),
                secs: secs.wire(map),
            },
            StatusKind::TitanBlessing(mods) => StatusKindW::TitanBlessing {
                mods: mods.wire(map),
            },
            StatusKind::EmpoweredAttack {
                bonus,
                slow,
                slow_secs,
            } => StatusKindW::EmpoweredAttack {
                bonus: bonus.wire(map),
                slow: slow.wire(map),
                slow_secs: slow_secs.wire(map),
            },
        }
    }
}
