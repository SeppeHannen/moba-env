//! Replay diagnostics. These records must never be embedded in a player observation.
use super::Named;
use moba_core::{Game, practice::Event, unit::UnitKind};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Boundary {
    passive: f64,
    preparing: Option<u32>,
    targets: Vec<Target>,
    facts: Vec<Fact>,
}

#[derive(Serialize)]
struct Target {
    unit: u32,
    observed: u32,
    in_range: bool,
}

#[derive(Serialize)]
struct Fact {
    tick: u32,
    unit: u32,
    #[serde(flatten)]
    event: Detail,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Detail {
    Spawn {
        wave: u32,
        body: &'static str,
    },
    Windup,
    Release,
    Contact,
    Damage {
        source: u32,
        player: bool,
        lost: f32,
        slot: Option<&'static str>,
        release: Option<u32>,
    },
    Death {
        killer: &'static str,
        gold: f32,
    },
}

/// Join observed identities to the drill timeline outside the player path.
pub(crate) fn boundary(game: &Game) -> Boundary {
    let drill = game.drill().expect("drill enabled");
    let actor = game.champion(drill.seat);
    let targets = game
        .units
        .iter()
        .filter_map(|unit| {
            if unit.team == actor.team
                || !matches!(&unit.kind,UnitKind::Minion(m) if m.lane==drill.lane)
            {
                return None;
            }
            let observed = game.visible_id(drill.seat.team(), unit.id)?;
            Some(Target {
                unit: unit.id.0,
                observed: observed.0,
                in_range: actor.can_act() && actor.in_range(unit, actor.stats.attack_range),
            })
        })
        .collect();
    let facts = drill
        .events
        .iter()
        .map(|fact| Fact {
            tick: fact.tick,
            unit: fact.target.0,
            event: match fact.event {
                Event::Spawn { wave, kind } => Detail::Spawn {
                    wave,
                    body: kind.name(),
                },
                Event::Windup => Detail::Windup,
                Event::Release => Detail::Release,
                Event::Contact => Detail::Contact,
                Event::Damage { source, cast, lost } => Detail::Damage {
                    lost,
                    slot: cast.map(|c| c.slot.name()),
                    release: cast.map(|c| c.release),
                    source: source.0,
                    player: source == actor.id,
                },
                Event::Death { killer, gold } => Detail::Death { killer, gold },
            },
        })
        .collect();
    Boundary {
        passive: drill.passive,
        preparing: actor
            .attack
            .windup_done_at
            .and(actor.attack.target)
            .map(|id| id.0),
        targets,
        facts,
    }
}
