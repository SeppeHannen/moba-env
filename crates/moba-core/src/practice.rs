//! Evaluation-only facts for the ten-wave exercise. Never exposed to player views.
use crate::unit::{MinionKind, UnitKind};
use crate::{Game, Lane, Seat, Tick, UnitId};

pub const WAVES: u32 = 10;

#[derive(Clone, Debug)]
pub struct Drill {
    pub seat: Seat,
    pub lane: Lane,
    pub passive: f64,
    pub events: Vec<Fact>,
}

/// Each fact belongs to the transition ending at the reported tick.
#[derive(Clone, Debug)]
pub struct Fact {
    pub tick: Tick,
    pub target: UnitId,
    pub event: Event,
}

#[derive(Clone, Debug)]
pub enum Event {
    Spawn {
        wave: u32,
        kind: MinionKind,
    },
    Windup,
    Release,
    Contact,
    Damage {
        source: UnitId,
        cast: Option<crate::abilities::CastOrigin>,
        lost: f32,
    },
    Death {
        killer: &'static str,
        gold: f32,
    },
}

impl Game {
    /// Enable normal combat with a finite wave schedule. The match owner holds other seats.
    pub fn start_drill(&mut self, seat: Seat, lane: Lane) {
        assert!(self.tick == 0 && self.config.player_controls && self.drill.is_none());
        self.drill = Some(Drill {
            seat,
            lane,
            passive: 0.,
            events: Vec::new(),
        });
    }

    /// Privileged records for replay scoring, independent of rendering and simulation decisions.
    pub fn drill(&self) -> Option<&Drill> {
        self.drill.as_ref()
    }

    /// Record the selected player's basic attack boundaries.
    pub(crate) fn note_attack(&mut self, attacker: UnitId, target: UnitId, event: Event) {
        if let Some(drill) = &self.drill
            && self.champion_id(drill.seat) == attacker
        {
            self.note_minion(target, event);
        }
    }

    /// Record facts only for the enemy wave selected by the drill.
    pub(crate) fn note_minion(&mut self, target: UnitId, event: Event) {
        let Some(drill) = &self.drill else { return };
        let Some(unit) = self.unit(target) else {
            return;
        };
        if unit.team != Some(drill.seat.team().other())
            || !matches!(&unit.kind,UnitKind::Minion(m) if m.lane==drill.lane)
        {
            return;
        }
        self.drill.as_mut().unwrap().events.push(Fact {
            tick: self.tick + 1,
            target,
            event,
        });
    }

    /// Settle attribution using the actual credited unit, even on simultaneous hits.
    pub(crate) fn note_death(&mut self, target: UnitId, source: Option<UnitId>, reward: f32) {
        let Some(drill) = &self.drill else { return };
        let killer = match source.and_then(|id| self.unit(id)).map(|u| &u.kind) {
            Some(UnitKind::Champion(c)) if c.seat == drill.seat => "player",
            Some(UnitKind::Structure(_)) => "tower",
            Some(UnitKind::Minion(_)) => "minion",
            None if self.minion_death_grace.contains(&target) => "minion",
            _ => "other",
        };
        let gold = if killer == "player" { reward } else { 0. };
        self.note_minion(target, Event::Death { killer, gold });
    }
}
