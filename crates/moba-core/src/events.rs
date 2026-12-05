use crate::game::Outcome;
use crate::map::{Objective, StructureKind};
use crate::types::{Lane, Seat, Team};

/// Something that happened in the match, recorded in `Game::events` with its tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    ChampionKilled {
        victim: Seat,
        killer: Option<Seat>,
        assists: Vec<Seat>,
    },
    StructureDestroyed {
        team: Team,
        kind: StructureKind,
        by: Option<Seat>,
    },
    ObjectiveSpawned(Objective),
    ObjectiveKilled {
        objective: Objective,
        team: Team,
        by: Option<Seat>,
    },
    BarracksRespawned {
        team: Team,
        lane: Lane,
    },
    GameOver(Outcome),
}

impl Event {
    /// Announcements are shown to both teams.
    pub fn is_announcement(&self) -> bool {
        match self {
            Event::ChampionKilled { .. }
            | Event::StructureDestroyed { .. }
            | Event::ObjectiveSpawned(_)
            | Event::ObjectiveKilled { .. }
            | Event::BarracksRespawned { .. }
            | Event::GameOver(_) => true,
        }
    }
}
