//! Bot matches: every seat's bot observes on its turn, and its commands are issued
//! (see `BotSeats`).

use super::ScriptedBot;
use crate::game::{Game, GameConfig};
use crate::observe::SeatObservation;
use crate::orders::{Command, Reject};
use crate::types::{Role, Seat, Tick};
use std::sync::Arc;

/// Plays a match with every seat a `ScriptedBot` until it has an outcome (at the
/// latest the time cap). Each seat decides every `decide_every_ticks` ticks.
pub fn run_bot_match(config: GameConfig, decide_every_ticks: u32) -> Game {
    run_bot_match_with(config, decide_every_ticks, &mut |_| {})
}

/// Like `run_bot_match`, showing the game to `on_tick` after every tick.
pub fn run_bot_match_with(
    config: GameConfig,
    decide_every_ticks: u32,
    on_tick: &mut dyn FnMut(&Game),
) -> Game {
    let mut game = Game::new(config);
    let mut seats = BotSeats::new(&game, decide_every_ticks);
    while game.outcome.is_none() {
        seats.decide(&mut game);
        game.tick();
        on_tick(&game);
    }
    game
}

/// The ten bots of a match, when each last observed, and what they issued.
pub(crate) struct BotSeats {
    bots: Vec<ScriptedBot>,
    every: u32,
    since: [Tick; 10],
    /// Commands issued per seat.
    pub issued: [u32; 10],
    /// Every rejected command: when, by whom, and why.
    pub rejects: Vec<(Tick, Seat, Command, Reject)>,
}

impl BotSeats {
    pub(crate) fn new(game: &Game, decide_every_ticks: u32) -> BotSeats {
        let config = &game.config;
        BotSeats {
            bots: Seat::ALL
                .map(|s| ScriptedBot::with_balance(s, config.seed, Arc::clone(&config.balance)))
                .into(),
            every: decide_every_ticks.max(1),
            since: [0; 10],
            issued: [0; 10],
            rejects: Vec::new(),
        }
    }

    /// The seats due on this tick decide and their commands are issued. Every due seat
    /// observes before any of them acts, so none sees what another did this tick.
    pub(crate) fn decide(&mut self, game: &mut Game) {
        let now = game.tick;
        let observed: Vec<SeatObservation> = Seat::ALL
            .into_iter()
            .filter(|&s| due(s, now, self.every))
            .map(|s| game.observe(s, self.since[s.0 as usize]))
            .collect();
        let map = Arc::clone(&game.map);
        for obs in observed {
            let i = obs.seat.0 as usize;
            self.since[i] = obs.tick;
            for cmd in self.bots[i].decide(&obs, &map) {
                self.issued[i] += 1;
                if let Err(reason) = game.issue_observed(obs.seat, cmd.clone()) {
                    self.rejects.push((now, obs.seat, cmd, reason));
                }
            }
        }
    }
}

/// Whether seat `seat` decides on tick `tick` when seats decide every `every` ticks:
/// roles are spread over the period, and both teams' seats of a role decide together.
pub(super) fn due(seat: Seat, tick: Tick, every: u32) -> bool {
    let every = every.max(1);
    let offset = seat.role().index() as u32 * every / Role::ALL.len() as u32;
    tick % every == offset
}
