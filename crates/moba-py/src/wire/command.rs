//! Commands on the wire. `parse` reads the dict `Engine.issue` takes (the schema is in
//! `_core.pyi`), by hand rather than through serde, so that whatever is wrong raises
//! `ValueError` with a short message naming the key: models read these messages. A
//! standing order crosses back out as the same dict that commands it, so an
//! observation's `me.order` reads like the command that set it.

use super::{List, Named, Wire};
use crate::engine::{IntArg, LAST_SEAT};
use moba_core::map::{CampId, MapData, camp_name};
use moba_core::orders::{Action, CastTarget, Command, StandingOrder};
use moba_core::{Reject, Seat, Slot, Tick, UnitId, Vec2};
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};
use serde::Serialize;

/// One command issued, as the command log keeps it.
pub(crate) struct LogEntry {
    /// The tick it was issued on.
    pub tick: Tick,
    pub seat: Seat,
    /// Who issued it: `"bot"` for the bots, else what `Engine.issue` was told.
    pub source: String,
    pub command: Command,
    pub result: Result<(), Reject>,
}

/// `{"tick", "seat", "source", "command", "result"}`, the command in the shape
/// `parse` reads, so that a replay can issue it again as it is.
#[derive(Serialize)]
pub(crate) struct LogEntryW {
    tick: Tick,
    seat: u8,
    source: String,
    command: CommandW,
    result: Option<&'static str>,
}

impl Wire for LogEntry {
    type Out = LogEntryW;
    fn wire(&self, map: &MapData) -> LogEntryW {
        let LogEntry {
            tick,
            seat,
            source,
            command,
            result,
        } = self;
        LogEntryW {
            tick: *tick,
            seat: seat.0,
            source: source.clone(),
            command: command.wire(map),
            result: result.err().map(Named::name),
        }
    }
}

/// The command `command` stands for. One that is not a dict raises `TypeError`;
/// anything wrong inside one (an unknown type, a missing or unknown key, a value of
/// the wrong type or out of range, an unknown name) raises `ValueError`.
pub(crate) fn parse(map: &MapData, command: &Bound<'_, PyAny>) -> PyResult<Command> {
    let dict = command.cast::<PyDict>().map_err(|_| {
        PyTypeError::new_err(format!(
            "a command must be a dict, got {}",
            type_name(command)
        ))
    })?;
    let mut f = Fields::new(dict)?;
    let kind = f.kind()?;
    if let Some((_, keys)) = KEYS.iter().find(|(name, _)| *name == kind) {
        f.takes_only(keys)?;
    }
    let order = Command::Order;
    let act = Command::Act;
    let command = match kind.as_str() {
        "hold" => order(StandingOrder::Hold),
        "move_to" => order(StandingOrder::MoveTo(f.point("point")?)),
        "attack_unit" => order(StandingOrder::AttackUnit {
            target: f.unit("target")?,
            cast: f.slots("cast")?,
        }),
        "attack_move" => order(StandingOrder::AttackMove(f.point("point")?)),
        "farm" => order(StandingOrder::Farm(f.named("lane")?)),
        "push" => order(StandingOrder::Push(f.named("lane")?)),
        "clear_camp" => order(StandingOrder::ClearCamp(f.camp(map, "camp")?)),
        "take_objective" => order(StandingOrder::TakeObjective(f.named("objective")?)),
        "follow" => order(StandingOrder::Follow(Seat(f.int("ally", 0, LAST_SEAT)?))),
        "retreat" => order(StandingOrder::Retreat),
        "cast" => act(Action::Cast {
            slot: f.named("ability")?,
            target: f.cast_target()?,
        }),
        "flash" => act(Action::Flash(f.point("point")?)),
        "smite" => act(Action::Smite(f.unit("target")?)),
        "heal" => act(Action::Heal),
        "recall" => act(Action::Recall),
        "buy" => act(Action::Buy(f.named("item")?)),
        "sell" => act(Action::Sell(f.named("item")?)),
        "use_potion" => act(Action::UsePotion),
        "level_up" => act(Action::LevelUp(f.named("ability")?)),
        "place_ward" => act(Action::PlaceWard {
            pos: f.point("point")?,
            kind: f.named("kind")?,
        }),
        "ping" => act(Action::Ping {
            pos: f.point("point")?,
            kind: f.named("kind")?,
        }),
        _ => {
            let message = format!("unknown command type {}", quoted(&kind));
            return Err(PyValueError::new_err(message));
        }
    };
    f.finish()?;
    Ok(command)
}

/// Each command type and the keys `parse` reads for it besides `"type"`. Any other key
/// is refused before a value is read, so a misspelled key is reported as unknown rather
/// than as the key it was meant to be, missing.
const KEYS: [(&str, &[&str]); 21] = [
    ("hold", &[]),
    ("move_to", &["point"]),
    ("attack_unit", &["target", "cast"]),
    ("attack_move", &["point"]),
    ("farm", &["lane"]),
    ("push", &["lane"]),
    ("clear_camp", &["camp"]),
    ("take_objective", &["objective"]),
    ("follow", &["ally"]),
    ("retreat", &[]),
    ("cast", &["ability", "unit", "point"]),
    ("flash", &["point"]),
    ("smite", &["target"]),
    ("heal", &[]),
    ("recall", &[]),
    ("buy", &["item"]),
    ("sell", &["item"]),
    ("use_potion", &[]),
    ("level_up", &["ability"]),
    ("place_ward", &["point", "kind"]),
    ("ping", &["point", "kind"]),
];

/// A command dict's entries, each marked once read, so that `finish` can name a key
/// the command does not take.
struct Fields<'py> {
    /// The command type once read; it starts every message about the other keys.
    command: String,
    entries: Vec<(String, Bound<'py, PyAny>, bool)>,
}

impl<'py> Fields<'py> {
    fn new(dict: &Bound<'py, PyDict>) -> PyResult<Fields<'py>> {
        let mut entries = Vec::with_capacity(dict.len());
        for (key, value) in dict.iter() {
            let Ok(name) = key.cast::<PyString>() else {
                let message = format!("command keys must be strings, got {}", type_name(&key));
                return Err(PyValueError::new_err(message));
            };
            entries.push((name.to_string_lossy().into_owned(), value, false));
        }
        Ok(Fields {
            command: String::new(),
            entries,
        })
    }

    /// A `ValueError` about the command read so far.
    fn error(&self, problem: impl std::fmt::Display) -> PyErr {
        PyValueError::new_err(format!("{}: {problem}", self.command))
    }

    /// The value under `key`, marking it read.
    fn optional(&mut self, key: &str) -> Option<Bound<'py, PyAny>> {
        let (_, value, read) = self.entries.iter_mut().find(|(k, ..)| k == key)?;
        *read = true;
        Some(value.clone())
    }

    fn required(&mut self, key: &str) -> PyResult<Bound<'py, PyAny>> {
        self.optional(key)
            .ok_or_else(|| self.error(format!("missing key {}", quoted(key))))
    }

    /// The command type, which the messages about every other key start with.
    fn kind(&mut self) -> PyResult<String> {
        let Some(value) = self.optional("type") else {
            return Err(PyValueError::new_err("missing key \"type\""));
        };
        let Ok(kind) = value.cast::<PyString>() else {
            let message = format!("type must be a string, got {}", type_name(&value));
            return Err(PyValueError::new_err(message));
        };
        self.command = kind.to_string_lossy().into_owned();
        Ok(self.command.clone())
    }

    /// Raises for the first key besides `"type"` that is not one of `keys`.
    fn takes_only(&self, keys: &[&str]) -> PyResult<()> {
        let unknown = |key: &&String| *key != "type" && !keys.contains(&key.as_str());
        match self.entries.iter().map(|(key, ..)| key).find(unknown) {
            Some(key) => Err(self.error(format!("unknown key {}", quoted(key)))),
            None => Ok(()),
        }
    }

    /// Raises for the first key the command has not read: one it does not take.
    fn finish(self) -> PyResult<()> {
        match self.entries.iter().find(|(.., read)| !read) {
            Some((key, ..)) => Err(self.error(format!("unknown key {}", quoted(key)))),
            None => Ok(()),
        }
    }

    /// `[x, y]`: a list or tuple of two ints or floats, finite as 32-bit floats.
    fn point(&mut self, key: &str) -> PyResult<Vec2> {
        let value = self.required(key)?;
        self.as_point(key, &value)
    }

    fn as_point(&self, key: &str, value: &Bound<'py, PyAny>) -> PyResult<Vec2> {
        let pair = match (value.cast::<PyList>(), value.cast::<PyTuple>()) {
            (Ok(list), _) if list.len() == 2 => Some((list.get_item(0)?, list.get_item(1)?)),
            (_, Ok(tuple)) if tuple.len() == 2 => Some((tuple.get_item(0)?, tuple.get_item(1)?)),
            _ => None,
        };
        let point = pair.and_then(|(x, y)| Some(Vec2::new(coordinate(&x)?, coordinate(&y)?)));
        point.ok_or_else(|| self.error(format!("{key} must be [x, y], two finite numbers")))
    }

    /// An int from `min` to `max` (not a bool).
    fn int<T: Into<u64> + TryFrom<u64>>(&mut self, key: &str, min: T, max: T) -> PyResult<T> {
        let value = self.required(key)?;
        self.as_int(key, &value, min, max)
    }

    fn as_int<T: Into<u64> + TryFrom<u64>>(
        &self,
        key: &str,
        value: &Bound<'py, PyAny>,
        min: T,
        max: T,
    ) -> PyResult<T> {
        if value.is_instance_of::<PyBool>() || !value.is_instance_of::<PyInt>() {
            return Err(self.error(format!("{key} must be an int, got {}", type_name(value))));
        }
        let int: IntArg = value.extract()?;
        int.get(&format!("{}: {key}", self.command), min, max)
    }

    /// A unit by the seat's team's observed id.
    fn unit(&mut self, key: &str) -> PyResult<UnitId> {
        let value = self.required(key)?;
        self.as_unit(key, &value)
    }

    fn as_unit(&self, key: &str, value: &Bound<'py, PyAny>) -> PyResult<UnitId> {
        Ok(UnitId(self.as_int(key, value, 0, u32::MAX)?))
    }

    fn named<T: Named>(&mut self, key: &str) -> PyResult<T> {
        let value = self.required(key)?;
        self.as_named(key, &value)
    }

    fn as_named<T: Named>(&self, key: &str, value: &Bound<'py, PyAny>) -> PyResult<T> {
        let name = value.cast::<PyString>().ok().map(|s| s.to_string_lossy());
        name.and_then(|n| T::from_name(&n)).ok_or_else(|| {
            // A long list (the shop catalog) is too much for a message: one example.
            let expected = match T::NAMES {
                [first, ..] if T::NAMES.len() > 6 => {
                    let count = T::NAMES.len();
                    format!("one of the {count} {key} ids, such as {}", quoted(first))
                }
                names => one_of(names),
            };
            self.error(format!("{key} must be {expected}, got {}", given(value)))
        })
    }

    /// An optional list of abilities, empty when the key is missing.
    fn slots(&mut self, key: &str) -> PyResult<Vec<Slot>> {
        let Some(value) = self.optional(key) else {
            return Ok(Vec::new());
        };
        let items = match (value.cast::<PyList>(), value.cast::<PyTuple>()) {
            (Ok(list), _) => list.iter().collect::<Vec<_>>(),
            (_, Ok(tuple)) => tuple.iter().collect(),
            _ => return Err(self.error(format!("{key} must be a list of abilities"))),
        };
        let slot =
            |(i, item): (usize, Bound<'py, PyAny>)| self.as_named(&format!("{key}[{i}]"), &item);
        items.into_iter().enumerate().map(slot).collect()
    }

    /// A camp by its landmark name.
    fn camp(&mut self, map: &MapData, key: &str) -> PyResult<CampId> {
        let value = self.required(key)?;
        let name = value.cast::<PyString>().ok().map(|s| s.to_string_lossy());
        let named = |name: &str| map.camps.iter().find(|c| camp_name(c) == name);
        let camp = name.and_then(|name| named(&name)).map(|c| c.id);
        camp.ok_or_else(|| {
            let example = quoted(&map.camps.first().map(camp_name).unwrap_or_default());
            self.error(format!(
                "{key} must be a camp name such as {example}, got {}",
                given(&value)
            ))
        })
    }

    /// A cast's target: `unit`, `point`, or neither, but not both.
    fn cast_target(&mut self) -> PyResult<CastTarget> {
        match (self.optional("unit"), self.optional("point")) {
            (Some(_), Some(_)) => Err(self.error("give \"unit\" or \"point\", not both")),
            (Some(unit), None) => Ok(CastTarget::Unit(self.as_unit("unit", &unit)?)),
            (None, Some(point)) => Ok(CastTarget::Point(self.as_point("point", &point)?)),
            (None, None) => Ok(CastTarget::None),
        }
    }
}

/// An int or float (not a bool) that is finite as a 32-bit float.
fn coordinate(value: &Bound<'_, PyAny>) -> Option<f32> {
    let number = !value.is_instance_of::<PyBool>()
        && (value.is_instance_of::<PyInt>() || value.is_instance_of::<PyFloat>());
    let x = number.then(|| value.extract::<f64>().ok()).flatten()? as f32;
    x.is_finite().then_some(x)
}

/// `"a"`, `"a" or "b"`, or `"a", "b", or "c"`.
fn one_of(names: &[&str]) -> String {
    let quoted: Vec<String> = names.iter().map(|n| quoted(n)).collect();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} or {b}"),
        [init @ .., last] => format!("{}, or {last}", init.join(", ")),
    }
}

/// What a message says was given: a string quoted, anything else by its type.
fn given(value: &Bound<'_, PyAny>) -> String {
    match value.cast::<PyString>() {
        Ok(s) => quoted(&s.to_string_lossy()),
        Err(_) => type_name(value),
    }
}

/// `s` in quotes, cut to its first 40 characters.
fn quoted(s: &str) -> String {
    const MAX: usize = 40;
    match s.char_indices().nth(MAX) {
        Some((cut, _)) => format!("{:?}...", &s[..cut]),
        None => format!("{s:?}"),
    }
}

fn type_name(value: &Bound<'_, PyAny>) -> String {
    let name = value.get_type().name();
    name.map_or_else(|_| "object".to_owned(), |n| n.to_string())
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum OrderW {
    Hold,
    MoveTo {
        point: List<f64, 2>,
    },
    AttackUnit {
        target: u32,
        cast: Vec<&'static str>,
    },
    AttackMove {
        point: List<f64, 2>,
    },
    Farm {
        lane: &'static str,
    },
    Push {
        lane: &'static str,
    },
    ClearCamp {
        camp: String,
    },
    TakeObjective {
        objective: &'static str,
    },
    Follow {
        ally: u8,
    },
    Retreat,
}

impl Wire for StandingOrder {
    type Out = OrderW;
    fn wire(&self, map: &MapData) -> OrderW {
        match self {
            StandingOrder::Hold => OrderW::Hold,
            StandingOrder::MoveTo(point) => OrderW::MoveTo {
                point: point.wire(map),
            },
            StandingOrder::AttackUnit { target, cast } => OrderW::AttackUnit {
                target: target.0,
                cast: cast.wire(map),
            },
            StandingOrder::AttackMove(point) => OrderW::AttackMove {
                point: point.wire(map),
            },
            StandingOrder::Farm(lane) => OrderW::Farm { lane: lane.name() },
            StandingOrder::Push(lane) => OrderW::Push { lane: lane.name() },
            StandingOrder::ClearCamp(camp) => OrderW::ClearCamp {
                camp: (map.camps.get(usize::from(camp.0)))
                    .map(camp_name)
                    .unwrap_or_default(),
            },
            StandingOrder::TakeObjective(objective) => OrderW::TakeObjective {
                objective: objective.name(),
            },
            StandingOrder::Follow(ally) => OrderW::Follow { ally: ally.0 },
            StandingOrder::Retreat => OrderW::Retreat,
        }
    }
}

/// A command as `parse` reads it: standing orders and actions share one namespace.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum CommandW {
    Order(OrderW),
    Act(ActionW),
}

impl Wire for Command {
    type Out = CommandW;
    fn wire(&self, map: &MapData) -> CommandW {
        match self {
            Command::Order(order) => CommandW::Order(order.wire(map)),
            Command::Act(action) => CommandW::Act(action.wire(map)),
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ActionW {
    Cast {
        ability: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        unit: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        point: Option<List<f64, 2>>,
    },
    Flash {
        point: List<f64, 2>,
    },
    Smite {
        target: u32,
    },
    Heal,
    Recall,
    Buy {
        item: &'static str,
    },
    Sell {
        item: &'static str,
    },
    UsePotion,
    LevelUp {
        ability: &'static str,
    },
    PlaceWard {
        point: List<f64, 2>,
        kind: &'static str,
    },
    Ping {
        point: List<f64, 2>,
        kind: &'static str,
    },
}

impl Wire for Action {
    type Out = ActionW;
    fn wire(&self, map: &MapData) -> ActionW {
        match self {
            Action::Cast { slot, target } => {
                let (unit, point) = match target {
                    CastTarget::None => (None, None),
                    CastTarget::Unit(unit) => (Some(unit.0), None),
                    CastTarget::Point(point) => (None, Some(point.wire(map))),
                };
                ActionW::Cast {
                    ability: slot.name(),
                    unit,
                    point,
                }
            }
            Action::Flash(point) => ActionW::Flash {
                point: point.wire(map),
            },
            Action::Smite(target) => ActionW::Smite { target: target.0 },
            Action::Heal => ActionW::Heal,
            Action::Recall => ActionW::Recall,
            Action::Buy(item) => ActionW::Buy { item: item.name() },
            Action::Sell(item) => ActionW::Sell { item: item.name() },
            Action::UsePotion => ActionW::UsePotion,
            Action::LevelUp(slot) => ActionW::LevelUp {
                ability: slot.name(),
            },
            Action::PlaceWard { pos, kind } => ActionW::PlaceWard {
                point: pos.wire(map),
                kind: kind.name(),
            },
            Action::Ping { pos, kind } => ActionW::Ping {
                point: pos.wire(map),
                kind: kind.name(),
            },
        }
    }
}
