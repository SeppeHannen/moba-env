//! `Engine`, one match driven from Python, `bot_match_hash`, and `canonical_command`.
//!
//! The first two run the simulation with the GIL released, so other Python threads
//! run meanwhile.
//!
//! Every integer argument is range-checked here: one out of range raises `ValueError`
//! naming the argument, never a panic and never PyO3's `OverflowError`; one that is
//! not an int raises `TypeError`.

use crate::wire::command::LogEntry;
use crate::wire::{self, Named, Wire};
use moba_core::bots::run_bot_match;
use moba_core::map::MapData;
use moba_core::{BotSeats, Command, Game, GameConfig, Reject, Seat, Tick};
use pyo3::exceptions::{PyOverflowError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyIterator;

/// A match on the standard map under the default balance. Seats listed in
/// `bot_seats` are played by scripted bots inside `advance`; the others hold until
/// told otherwise.
#[pyclass(module = "moba_env._core")]
pub struct Engine {
    game: Game,
    bots: BotSeats,
    /// The seats `bots` plays, which Python may observe but not command.
    bot_seats: Vec<Seat>,
    log: CommandLog,
}

/// Every command issued, Python's and the bots'.
#[derive(Default)]
struct CommandLog {
    /// Those since the last `drain_command_log`, in issue order.
    entries: Vec<LogEntry>,
    /// Per seat, over the whole match: commands issued, and how many were rejected.
    issued: [u64; Seat::ALL.len()],
    rejected: [u64; Seat::ALL.len()],
}

impl CommandLog {
    fn record(
        &mut self,
        tick: Tick,
        seat: Seat,
        source: String,
        command: Command,
        result: Result<(), Reject>,
    ) {
        self.issued[usize::from(seat.0)] += 1;
        self.rejected[usize::from(seat.0)] += u64::from(result.is_err());
        self.entries.push(LogEntry {
            tick,
            seat,
            source,
            command,
            result,
        });
    }
}

#[pymethods]
impl Engine {
    #[new]
    #[pyo3(
        signature = (
            seed,
            *,
            max_game_secs = IntArg::Fits(GameConfig::default().max_game_secs.into()),
            player_controls = false,
            bot_seats = IntsArg::default(),
            bot_decide_every_ticks = IntArg::Fits(10),
        ),
        text_signature = "(seed, *, max_game_secs=2400, player_controls=False, bot_seats=(), bot_decide_every_ticks=10)",
    )]
    fn new(
        seed: IntArg,
        max_game_secs: IntArg,
        player_controls: bool,
        bot_seats: IntsArg<'_>,
        bot_decide_every_ticks: IntArg,
    ) -> PyResult<Engine> {
        let config = GameConfig {
            seed: seed.get("seed", 0, u64::MAX)?,
            max_game_secs: max_game_secs.get("max_game_secs", 1, u32::MAX)?,
            ..if player_controls {
                GameConfig::player_match()
            } else {
                GameConfig::default()
            }
        };
        let every = bot_decide_every_ticks.get("bot_decide_every_ticks", 1, u32::MAX)?;
        let seats = bot_seats.seats("bot_seats")?;
        if player_controls && !seats.is_empty() {
            return Err(PyValueError::new_err(
                "player matches require screen controls for every seat",
            ));
        }
        let game = Game::new(config);
        let bots = BotSeats::for_seats(&game, every, &seats);
        Ok(Engine {
            game,
            bots,
            bot_seats: seats,
            log: CommandLog::default(),
        })
    }

    /// Ticks played so far.
    #[getter]
    fn tick(&self) -> u32 {
        self.game.tick
    }

    /// Game time in seconds: the tick over the tick rate, worked out in `f64` so that
    /// one tick reads exactly 0.05 in Python, not the widened `f32` of
    /// `Game::game_secs`.
    #[getter]
    fn game_secs(&self) -> f64 {
        wire::game_secs(self.game.tick)
    }

    /// `None` while the game runs; once it has ended, `winner` (`"blue"`, `"red"`,
    /// or `None` for a draw), `reason` (`"core_destroyed"` or `"time_cap"`), and
    /// `tick`, the tick it ended on.
    #[getter]
    fn outcome<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        let outcome = self.game.outcome.wire(&self.game.map);
        outcome.map(|o| wire::to_python(py, &o)).transpose()
    }

    /// What `seat` sees now, laid out as `_core.pyi` documents; announcements and
    /// pings are those at or after tick `since`. Every seat may be observed, bots'
    /// included.
    #[pyo3(signature = (seat, since = IntArg::Fits(0)), text_signature = "(self, seat, since=0)")]
    fn observe<'py>(
        &self,
        py: Python<'py>,
        seat: IntArg,
        since: IntArg,
    ) -> PyResult<Bound<'py, PyAny>> {
        let seat = Seat(seat.get("seat", 0, LAST_SEAT)?);
        let since = since.get("since", 0, u32::MAX)?;
        let obs = self.game.observe(seat, since);
        wire::to_python(py, &wire::observation::observation(&obs, &self.game.map))
    }

    /// Issues `command` for `seat`'s champion: `None` once it is accepted, else why it
    /// was refused, in snake_case (`"not_enough_gold"`). The schema is in `_core.pyi`;
    /// unit ids in it are the seat's team's observed ids. A command that is not a dict
    /// raises `TypeError`, a malformed one `ValueError`, as does a seat a bot plays.
    /// Every command that does not raise enters the command log under `source`.
    #[pyo3(
        signature = (seat, command, *, source = String::from("agent")),
        text_signature = "(self, seat, command, *, source='agent')",
    )]
    fn issue(
        &mut self,
        seat: IntArg,
        command: &Bound<'_, PyAny>,
        source: String,
    ) -> PyResult<Option<&'static str>> {
        let seat = Seat(seat.get("seat", 0, LAST_SEAT)?);
        if self.bot_seats.contains(&seat) {
            let message = format!("seat {} is played by a bot", seat.0);
            return Err(PyValueError::new_err(message));
        }
        let command = wire::command::parse(&self.game.map, command)?;
        let result = self.game.issue_observed(seat, command.clone());
        self.log
            .record(self.game.tick, seat, source, command, result);
        Ok(result.err().map(Named::name))
    }

    /// Select a single lane before issuing commands. All other seats stay at home.
    fn start_drill(&mut self, seat: IntArg, lane: &str) -> PyResult<()> {
        let seat = Seat(seat.get("seat", 0, LAST_SEAT)?);
        let lane = moba_core::Lane::from_name(lane)
            .ok_or_else(|| PyValueError::new_err("Expected top, mid or bot"))?;
        if self.game.tick != 0
            || !self.game.config.player_controls
            || self.game.drill().is_some()
            || !self.log.entries.is_empty()
        {
            return Err(PyValueError::new_err("Expected a fresh player match"));
        }
        self.game.start_drill(seat, lane);
        Ok(())
    }

    /// Privileged scoring data for this boundary only.
    fn drill_boundary<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        if self.game.drill().is_none() {
            return Err(PyValueError::new_err("Expected a farming drill"));
        }
        wire::to_python(py, &wire::practice::boundary(&self.game))
    }

    /// Static terrain shared by rendering and route planning.
    fn terrain<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        wire::to_python(py, &wire::arena::terrain(&self.game))
    }

    /// Camera-independent effects with only currently visible observed endpoints.
    fn cues<'py>(&self, py: Python<'py>, seat: IntArg) -> PyResult<Bound<'py, PyAny>> {
        let seat = Seat(seat.get("seat", 0, LAST_SEAT)?);
        wire::to_python(py, &wire::arena::cues(&self.game, seat))
    }

    /// Sample team sight at requested ground positions for the fog overlay.
    fn sight(&self, seat: IntArg, points: Vec<(f32, f32)>) -> PyResult<Vec<bool>> {
        let team = Seat(seat.get("seat", 0, LAST_SEAT)?).team();
        Ok(points
            .into_iter()
            .map(|(x, y)| {
                moba_core::vision::sees_point(&self.game, team, moba_core::Vec2::new(x, y))
            })
            .collect())
    }

    /// The events since the match began, from the `since_index`-th on, each
    /// `{"tick", "event"}`.
    #[pyo3(
        signature = (since_index = IntArg::Fits(0)),
        text_signature = "(self, since_index=0)",
    )]
    fn events<'py>(&self, py: Python<'py>, since_index: IntArg) -> PyResult<Bound<'py, PyAny>> {
        let since = since_index.get("since_index", 0, u64::MAX)?;
        let events = usize::try_from(since)
            .ok()
            .and_then(|i| self.game.events.get(i..));
        wire::to_python(py, &events.unwrap_or_default().wire(&self.game.map))
    }

    /// Every command issued since the last drain, Python's and the bots', in issue
    /// order: `{"tick", "seat", "source", "command", "result"}`.
    fn drain_command_log<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let entries = wire::to_python(py, &self.log.entries.wire(&self.game.map))?;
        self.log.entries.clear();
        Ok(entries)
    }

    /// The match's fixed data under the names commands use: seats, map, champions
    /// with their kits, summoner spells, and items (see `_core.pyi`).
    fn catalog<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        wire::to_python(py, &wire::catalog::catalog(&self.game))
    }

    /// The whole state, omniscient and with internal unit ids, for recording and
    /// replays: `tick`, `game_secs`, `hash` (`state_hash`), every unit with its
    /// position and HP rounded to a tenth, `teams` (`team_stats`), and `objectives`.
    fn snapshot<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        wire::to_python(py, &wire::snapshot::snapshot(&self.game))
    }

    /// Blue's totals, then Red's: `gold_earned`, `xp`, `kills`,
    /// `structures_destroyed`, `ember_stacks`, and `titans`.
    fn team_stats<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        wire::to_python(py, &wire::snapshot::team_stats(&self.game))
    }

    /// Seats 0 to 9: each champion's match log, its epic objective kills, and the
    /// commands issued for it from every source (`commands_issued`) and how many of
    /// those were rejected (`commands_rejected`).
    fn seat_stats<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let CommandLog {
            issued, rejected, ..
        } = &self.log;
        wire::to_python(
            py,
            &wire::snapshot::seat_stats(&self.game, issued, rejected),
        )
    }

    /// Plays up to `ticks` ticks and returns how many it played, fewer when the game
    /// ends first. Each tick the bots due decide, then the game ticks, as in
    /// `run_bot_match`. Other threads run meanwhile, but this engine stays borrowed: a
    /// thread that uses it before `advance` returns gets a `RuntimeError`.
    fn advance(&mut self, py: Python<'_>, ticks: IntArg) -> PyResult<u64> {
        let ticks = ticks.get("ticks", 0, u64::MAX)?;
        let Engine {
            game, bots, log, ..
        } = self;
        Ok(py.detach(|| {
            let mut played = 0;
            while played < ticks && game.outcome.is_none() {
                for (seat, command, result) in bots.decide(game) {
                    log.record(game.tick, seat, "bot".to_owned(), command, result);
                }
                game.tick();
                played += 1;
            }
            played
        }))
    }

    /// Fingerprint of all simulation state: equal for two games that would play on
    /// alike.
    fn state_hash(&self) -> u64 {
        self.game.state_hash()
    }
}

/// `command` as the command log holds it once issued: read as `Engine.issue` reads it,
/// raising as it does, then written back out, so every value is in the engine's own
/// form (a point's coordinates the 32-bit floats it keeps, `attack_unit`'s `cast`
/// always present). Unit ids stay as given.
#[pyfunction]
pub fn canonical_command<'py>(
    py: Python<'py>,
    command: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let map = MapData::standard();
    let command = wire::command::parse(&map, command)?;
    wire::to_python(py, &command.wire(&map))
}

/// The final state hash of the match `run_bot_match` plays for `seed`, every seat a
/// bot deciding every `decide_every_ticks` ticks.
#[pyfunction]
#[pyo3(
    signature = (seed, decide_every_ticks = IntArg::Fits(10)),
    text_signature = "(seed, decide_every_ticks=10)",
)]
pub fn bot_match_hash(py: Python<'_>, seed: IntArg, decide_every_ticks: IntArg) -> PyResult<u64> {
    let config = GameConfig {
        seed: seed.get("seed", 0, u64::MAX)?,
        ..GameConfig::default()
    };
    let every = decide_every_ticks.get("decide_every_ticks", 1, u32::MAX)?;
    Ok(py.detach(|| run_bot_match(config, every).state_hash()))
}

/// The highest seat number: seat arguments run from 0 to this, the core's seats.
pub(crate) const LAST_SEAT: u8 = Seat::ALL[Seat::ALL.len() - 1].0;

/// A Python int argument of any size. PyO3 raises `OverflowError` for an int that
/// does not fit the Rust type asked for; this keeps such an int so that `get` can
/// raise `ValueError` naming the argument. A value that is not an int still raises
/// `TypeError`.
pub enum IntArg {
    Fits(u64),
    /// Below 0 or above `u64::MAX`, as Python prints it.
    Beyond(String),
}

impl FromPyObject<'_, '_> for IntArg {
    type Error = PyErr;

    fn extract(ob: Borrowed<'_, '_, PyAny>) -> PyResult<IntArg> {
        match ob.extract::<u64>() {
            Ok(n) => Ok(IntArg::Fits(n)),
            Err(e) if e.is_instance_of::<PyOverflowError>(ob.py()) => {
                // `str` fails only for an int too long for Python to print.
                let text = ob
                    .str()
                    .map_or("an int too long to print".into(), |s| s.to_string());
                Ok(IntArg::Beyond(text))
            }
            Err(e) => Err(e),
        }
    }
}

impl IntArg {
    /// The value if it lies from `min` to `max`, else a `ValueError` naming `name`.
    pub(crate) fn get<T: Into<u64> + TryFrom<u64>>(
        &self,
        name: &str,
        min: T,
        max: T,
    ) -> PyResult<T> {
        let (min, max) = (min.into(), max.into());
        let given = match self {
            IntArg::Fits(n) => {
                if (min..=max).contains(n)
                    && let Ok(value) = T::try_from(*n)
                {
                    return Ok(value);
                }
                n.to_string()
            }
            IntArg::Beyond(text) => text.clone(),
        };
        Err(PyValueError::new_err(format!(
            "{name} must be from {min} to {max}, got {given}"
        )))
    }
}

/// Any iterable of Python ints, drawn on only as `seats` checks each one.
#[derive(Default)]
pub struct IntsArg<'py>(Option<Bound<'py, PyIterator>>);

impl<'py> FromPyObject<'_, 'py> for IntsArg<'py> {
    type Error = PyErr;

    fn extract(ob: Borrowed<'_, 'py, PyAny>) -> PyResult<IntsArg<'py>> {
        Ok(IntsArg(Some(ob.try_iter()?)))
    }
}

impl IntsArg<'_> {
    /// The seats listed, each from 0 to 9 and listed once, else a `ValueError` naming
    /// `name` (a `TypeError` for one that is not an int). Each is checked as it is
    /// drawn, so an endless iterable raises by its eleventh item rather than being
    /// collected first.
    fn seats(&self, name: &str) -> PyResult<Vec<Seat>> {
        let mut seats = Vec::new();
        let Some(ints) = &self.0 else {
            return Ok(seats);
        };
        for item in ints.clone() {
            let item = item?;
            let int: IntArg = item.extract().map_err(|_| {
                let given = item.get_type().name().map_or("?".into(), |n| n.to_string());
                PyTypeError::new_err(format!("a seat in {name} must be an int, got {given}"))
            })?;
            let seat = Seat(int.get(&format!("a seat in {name}"), 0, LAST_SEAT)?);
            if seats.contains(&seat) {
                return Err(PyValueError::new_err(format!(
                    "{name} lists seat {} twice",
                    seat.0
                )));
            }
            seats.push(seat);
        }
        Ok(seats)
    }
}
