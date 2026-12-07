//! Bot matches: every seat's bot observes on its turn, and its commands are issued
//! (see `BotSeats`, which can also play only some seats, leaving the rest to the
//! caller).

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

/// Scripted bots for some or all seats of a match, when each last observed, and what
/// they issued. Seats without a bot are left to the caller.
pub struct BotSeats {
    /// In seat order.
    bots: Vec<ScriptedBot>,
    every: u32,
    since: [Tick; 10],
    /// Commands issued per seat.
    pub issued: [u32; 10],
    /// Every rejected command: when, by whom, and why.
    pub rejects: Vec<(Tick, Seat, Command, Reject)>,
}

impl BotSeats {
    /// Bots for all ten seats.
    pub fn new(game: &Game, decide_every_ticks: u32) -> BotSeats {
        BotSeats::for_seats(game, decide_every_ticks, &Seat::ALL)
    }

    /// Bots for `seats` only, each deciding every `decide_every_ticks` ticks. A seat
    /// must be listed at most once; with none listed, no bot ever issues anything.
    pub fn for_seats(game: &Game, decide_every_ticks: u32, seats: &[Seat]) -> BotSeats {
        let config = &game.config;
        let mut seats = seats.to_vec();
        seats.sort();
        debug_assert!(
            seats.windows(2).all(|w| w[0] != w[1]),
            "a seat listed twice: {seats:?}"
        );
        BotSeats {
            bots: (seats.into_iter())
                .map(|s| ScriptedBot::with_balance(s, config.seed, Arc::clone(&config.balance)))
                .collect(),
            every: decide_every_ticks.max(1),
            since: [0; 10],
            issued: [0; 10],
            rejects: Vec::new(),
        }
    }

    /// The seats due on this tick decide and their commands are issued, in seat
    /// order. Every due seat observes before any of them acts, so none sees what
    /// another did this tick. Returns each command issued, in issue order, with the
    /// result `Game::issue_observed` gave it.
    pub fn decide(&mut self, game: &mut Game) -> Vec<(Seat, Command, Result<(), Reject>)> {
        let now = game.tick;
        let observed: Vec<(usize, SeatObservation)> = (self.bots.iter().enumerate())
            .filter(|(_, bot)| due(bot.seat, now, self.every))
            .map(|(k, bot)| (k, game.observe(bot.seat, self.since[bot.seat.0 as usize])))
            .collect();
        let map = Arc::clone(&game.map);
        let mut issued = Vec::new();
        for (k, obs) in observed {
            let i = obs.seat.0 as usize;
            self.since[i] = obs.tick;
            for cmd in self.bots[k].decide(&obs, &map) {
                self.issued[i] += 1;
                let result = game.issue_observed(obs.seat, cmd.clone());
                if let Err(reason) = result {
                    self.rejects.push((now, obs.seat, cmd.clone(), reason));
                }
                issued.push((obs.seat, cmd, result));
            }
        }
        issued
    }
}

/// Whether seat `seat` decides on tick `tick` when seats decide every `every` ticks:
/// roles are spread over the period, and both teams' seats of a role decide together.
pub(super) fn due(seat: Seat, tick: Tick, every: u32) -> bool {
    let every = every.max(1);
    // In u64: role index times `every` overflows u32 once `every` passes 2^30.
    let offset = seat.role().index() as u64 * u64::from(every) / Role::ALL.len() as u64;
    u64::from(tick % every) == offset
}
