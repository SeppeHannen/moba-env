"""`verify_replay`: plays a recorded match again and checks that it comes out the same.

A replay (`replay.jsonl`, see `moba_env.llm.record`) is replayed on a fresh `Engine`
with no bot seats and the header's seed and time cap, which issues every recorded
command at its tick, in the order recorded and under its recorded source. First the
header's rules version must be this engine's: rules changed since cannot reproduce
the match, and the report says so rather than where it first differs. The header
must agree with the config it carries (seed, time cap, and each seat's kind and label),
and a command must come from source `"bot"` if and only if a bot plays its seat. That
reproduces the match because of how the engine logs commands, each with the tick it
was issued on: a command issued between two `advance` calls with the tick about to be
played, and a bot's, which `advance` issues at the start of each tick before playing
it, with that tick. So a tick's commands in log order are those issued before
`advance`, then the bots', just as the game got them before playing the tick, and
issuing them in that order before playing the tick gives it the same commands.

The checks: each command must log again exactly as recorded, its result included; at
each snapshot the engine's own snapshot, state hash and all, and the events since the
last one must be those recorded; and at the end the outcome and each seat's stats
must be the engine's. The stats count the commands issued and rejected for each seat,
so they also catch a rejected command added or dropped, which changes no state. The
snapshots must come at tick 0, every 10 ticks, and at the game's end, and each tick's
commands after the snapshot before them. Verification stops at the first difference,
since everything after it differs too.

A replay whose match was aborted verifies up to its last snapshot, and its tail too:
the engine plays on to the aborted line's tick (before the next snapshot was due),
where the events since the last snapshot and each seat's stats must be those recorded.
A replay that just stops (a crash, a cut file) does not verify.
"""

import itertools
import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from moba_env._core import RULES_VERSION, Engine
from moba_env.llm.config import parse_config
from moba_env.llm.errors import ConfigError

__all__ = ["VerifyReport", "verify_replay"]

# The replay format this reads (`moba_env.llm.record.REPLAY_FORMAT`).
FORMAT = 1
# The ticks between two snapshots.
SNAPSHOT_TICKS = 10


@dataclass
class VerifyReport:
    """What `verify_replay` found: whether the replay verifies, how far it was
    reproduced (`ticks`, the tick of the last snapshot reproduced, and
    `snapshots_checked`, how many were), and the difference found, if any."""

    ok: bool
    ticks: int
    snapshots_checked: int
    mismatches: list[str]


def verify_replay(path: Path) -> VerifyReport:
    """Plays the replay at `path` again and reports whether it reproduces the match (see
    the module docstring). A file that cannot be read raises `OSError`; anything wrong
    in it is a mismatch, never an exception."""
    replay = _Replay()
    mismatch = None
    n = 0
    with path.open("rb") as f:
        for n, raw in enumerate(f, 1):
            mismatch = _check(replay, raw)
            if mismatch is not None:
                mismatch = f"line {n}: {mismatch}"
                break
    if mismatch is None and replay.ending is None:
        mismatch = (
            f"the replay stops after line {n} without an end or aborted line"
            if n
            else "the replay is empty"
        )
    return VerifyReport(
        ok=mismatch is None,
        ticks=replay.ticks,
        snapshots_checked=replay.snapshots,
        mismatches=[] if mismatch is None else [mismatch],
    )


class _Mismatch(Exception):
    """The replay differs from what the engine plays, as the message says."""


def _check(replay: "_Replay", raw: bytes) -> str | None:
    """Checks the line `raw`: `None` when it matches, else the difference."""
    try:
        line = json.loads(raw)
    except (ValueError, RecursionError):
        return "not valid JSON"
    if not isinstance(line, dict):
        return "not a JSON object"
    try:
        replay.check(line)
    except _Mismatch as e:
        return str(e)
    except (KeyError, TypeError, ValueError, RecursionError) as e:
        return f"malformed {line['type']} line: {type(e).__name__}: {e}"
    return None


class _Replay:
    """The engine replaying a replay, and what it has checked so far."""

    def __init__(self) -> None:
        self.engine: Engine | None = None
        # Each seat's kind, as the header gives it.
        self.kinds: list[str] = []
        # The tick of the last snapshot reproduced, and how many were.
        self.last: int | None = None
        self.snapshots = 0
        # The events checked so far, and those recorded since.
        self.events_checked = 0
        self.events: list[dict[str, Any]] = []
        # `"end"` or `"aborted"` once that line is read.
        self.ending: str | None = None

    @property
    def ticks(self) -> int:
        return 0 if self.last is None else self.last

    def check(self, line: dict[str, Any]) -> None:
        if "type" not in line:
            raise _Mismatch("a line without a type")
        kind = line["type"]
        if self.engine is None:
            if kind != "header":
                raise _Mismatch(f"the replay starts with a {_json(kind)} line, not its header")
            self.engine = self._header(line)
        elif self.ending is not None:
            raise _Mismatch(f"a {_json(kind)} line after the {self.ending} line")
        elif kind == "header":
            raise _Mismatch("a second header")
        elif kind == "commands":
            self._commands(self.engine, line["tick"], line["entries"])
        elif kind == "event":
            self.events.append({"tick": line["tick"], "event": line["event"]})
        elif kind == "snapshot":
            self._snapshot(self.engine, {k: v for k, v in line.items() if k != "type"})
        elif kind == "end":
            self._end(self.engine, line["outcome"], line["seat_stats"])
        elif kind == "aborted":
            self._aborted(self.engine, line["tick"], line["reason"], line["seat_stats"])
        else:
            raise _Mismatch(f"unknown line type {_json(kind)}")

    def _header(self, line: dict[str, Any]) -> Engine:
        if line["format"] != FORMAT:
            raise _Mismatch(f"replay format {_json(line['format'])}, not {FORMAT}")
        if line["rules_version"] != RULES_VERSION:
            raise _Mismatch(
                f"recorded with rules version {_json(line['rules_version'])},"
                f" this engine is {RULES_VERSION}"
            )
        try:
            config = parse_config(line["config"])
        except ConfigError as e:
            raise _Mismatch(f"the header's config does not parse: {e}") from None
        for key, value in (("seed", config.seed), ("max_game_secs", config.max_game_secs)):
            if line[key] != value:
                raise _Mismatch(f"the header's {key} is {_json(line[key])}, its config's {value}")
        seats = [{"kind": seat.kind, "label": seat.label} for seat in config.seats]
        pairs = itertools.zip_longest(line["seats"], seats)
        for n, (seat, configured) in enumerate(pairs):
            if seat != configured:
                raise _Mismatch(
                    f"the header's seat {n} is {_json(seat)}, its config's {_json(configured)}"
                )
        self.kinds = [seat["kind"] for seat in seats]
        engine = Engine(line["seed"], max_game_secs=line["max_game_secs"])
        catalog = engine.catalog()
        for key in ("map_version", "balance_version"):
            if line[key] != catalog[key]:
                raise _Mismatch(
                    f"recorded with {key} {_json(line[key])}, and this engine's is {catalog[key]}"
                )
        return engine

    def _commands(self, engine: Engine, tick: int, entries: list[dict[str, Any]]) -> None:
        what = f"the commands line at tick {tick}"
        if tick < engine.tick:
            raise _Mismatch(f"{what} comes after tick {engine.tick}")
        if engine.outcome is not None:
            raise _Mismatch(f"commands at tick {tick}, after the game's end")
        # Checked before playing on, so a commands line plays fewer than 10 ticks.
        due = tick // SNAPSHOT_TICKS * SNAPSHOT_TICKS
        if self.last != due:
            raise _Mismatch(f"no snapshot at tick {due}, before the commands at tick {tick}")
        self._play_to(engine, tick, what)
        for entry in entries:
            seat, command = entry["seat"], entry["command"]
            what = f"tick {tick}: seat {seat}'s command {_json(command)}"
            try:
                engine.issue(seat, command, source=entry["source"])
            except (TypeError, ValueError) as e:
                raise _Mismatch(f"{what} raised {type(e).__name__}: {e}") from None
            [again] = engine.drain_command_log()
            if again != entry:
                raise _Mismatch(f"{what} logs as {_json(again)}, recorded as {_json(entry)}")
            kind = self.kinds[again["seat"]]
            if (again["source"] == "bot") != (kind == "bot"):
                raise _Mismatch(
                    f"{what} has source {_json(again['source'])}, and the header says seat"
                    f" {again['seat']} is {_json(kind)}"
                )

    def _snapshot(self, engine: Engine, snap: dict[str, Any]) -> None:
        tick = snap["tick"]
        due = 0 if self.last is None else self.last + SNAPSHOT_TICKS
        # Only the game's end comes between two ticks of the grid.
        if not (tick == due or self.last is not None and self.last < tick < due):
            raise _Mismatch(f"no snapshot at tick {due}, before the one at tick {tick}")
        self._play_to(engine, tick, f"the snapshot at tick {tick}")
        mine = engine.snapshot()
        if mine["hash"] != snap["hash"]:
            raise _Mismatch(
                f"tick {tick}: the state hash is {mine['hash']:#018x},"
                f" recorded as {_hex(snap['hash'])}"
            )
        if mine != snap:
            raise _Mismatch(
                f"tick {tick}: the snapshot differs from the recorded one, its hash the same"
            )
        if tick != due and engine.outcome is None:
            raise _Mismatch(f"a snapshot at tick {tick}, off the grid, before the game's end")
        self._check_events(engine, tick)
        self.last = tick
        self.snapshots += 1

    def _check_events(self, engine: Engine, tick: int) -> None:
        """Checks the events recorded since the last check against the engine's."""
        events = engine.events(self.events_checked)
        pairs = itertools.zip_longest(events, self.events)
        for i, (event, recorded) in enumerate(pairs, self.events_checked):
            if event != recorded:
                raise _Mismatch(
                    f"tick {tick}: event {i} replays as {_json(event)},"
                    f" recorded as {_json(recorded)}"
                )
        self.events_checked += len(events)
        self.events = []

    def _end(self, engine: Engine, outcome: dict[str, Any], stats: list[dict[str, Any]]) -> None:
        if engine.outcome is None:
            raise _Mismatch(f"an end line at tick {engine.tick}, where the game has not ended")
        if engine.outcome != outcome:
            raise _Mismatch(f"the outcome is {_json(engine.outcome)}, recorded as {_json(outcome)}")
        _check_stats(engine, stats, "the end")
        self.ending = "end"

    def _aborted(self, engine: Engine, tick: int, reason: str, stats: list[dict[str, Any]]) -> None:
        if not isinstance(reason, str):
            raise _Mismatch(f"the aborted line's reason is {_json(reason)}, not text")
        what = f"the aborted line at tick {tick}"
        if tick < engine.tick:
            raise _Mismatch(f"{what} comes after tick {engine.tick}")
        due = 0 if self.last is None else self.last + SNAPSHOT_TICKS
        if tick > due:
            raise _Mismatch(f"no snapshot at tick {due}, before {what}")
        self._play_to(engine, tick, what)
        self._check_events(engine, tick)
        _check_stats(engine, stats, "the aborted line")
        self.ending = "aborted"

    @staticmethod
    def _play_to(engine: Engine, tick: int, what: str) -> None:
        if tick < engine.tick:
            raise _Mismatch(f"{what} comes after tick {engine.tick}")
        engine.advance(tick - engine.tick)
        if engine.tick != tick:
            raise _Mismatch(f"the game ends at tick {engine.tick}, before {what}")


def _check_stats(engine: Engine, stats: list[dict[str, Any]], where: str) -> None:
    """Checks each seat's recorded `stats` against the engine's."""
    for seat, (mine, recorded) in enumerate(itertools.zip_longest(engine.seat_stats(), stats)):
        if mine != recorded:
            raise _Mismatch(
                f"{where}: seat {seat}'s stats replay as {_json(mine)}, recorded as {_json(recorded)}"
            )


def _json(value: Any) -> str:
    return json.dumps(value, separators=(",", ":"))


def _hex(value: Any) -> str:
    return f"{value:#018x}" if isinstance(value, int) else _json(value)
