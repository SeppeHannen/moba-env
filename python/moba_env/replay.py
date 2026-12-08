"""`verify_replay`: plays a recorded match again and checks that it comes out the same.

A replay (`replay.jsonl`, see `moba_env.llm.record`) is replayed on a fresh `Engine`
with no bot seats and the header's seed and time cap, which issues every recorded
command at its tick, in the order recorded and under its recorded source. First the
header's rules version must be this engine's: rules changed since cannot reproduce the
match, and the report says so rather than where it first differs. The header must agree
with the config it carries (seed, time cap, and each seat's kind and label), and a
command must come from its seat's player: from source `"bot"` for a bot's seat, and for
a model's from `"agent"` or, with the config's `auto_level` on, `"auto_level"`. With it
on, at each round's tick each model seat has its turn, in the runner's order
(`moba_env.llm.runner`): its agent commands, then the skill points the runner's own rule
(`auto_level`) spends after them, spent here again on the replayed state. The replay's
auto_level commands must be exactly those, and none where the rule spends none, at every
round's tick, one with no commands line included, and a seat's agent command must not
come after them. Only the round an aborted match stopped in, at the aborted line's tick,
may leave out the seats after the last one it has commands of, as the runner may have
stopped before their turns. That reproduces the match because of how the engine logs
commands, each with the tick it was issued on: a command issued between two `advance`
calls with the tick about to be played, and a bot's, which `advance` issues at the start
of each tick before playing it, with that tick. So a tick's commands in log order are
those issued before `advance`, then the bots', just as the game got them before playing
the tick, and issuing them in that order before playing the tick gives it the same
commands.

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

With a `transcripts` directory beside the replay, as a match directory has, a replay
that verifies has its transcripts checked against it too (`moba_env.llm.record`). Each
seat a model plays must have a line for each round, at its tick, in order: the rounds
come every `decision_interval` of the header's config from tick 0 to the game's end, and
the round an aborted match stopped in may have a line or not, as the match can stop
before or while writing them. Each line's reply `text` must read again
(`parse_decision`) as its recorded `decision`, or a call that timed out have none, and
the commands it `issued`, with their results, must be the replay's agent commands for
its seat at its tick, in order. A reply is read again only by the harness it was
recorded by, the header's `harness_version` (`moba_env.HARNESS_VERSION`), as an older
one may read it otherwise: under an older one the report notes that it was not, and the
rest is checked still. A header without a version, or with one this build never had,
does not verify. Every agent command in the replay must be in a transcript line, but
those of the round an aborted match stopped in, as the match can stop between issuing a
decision and writing its line, and only a seat a model plays may have a transcript.
Without the directory the replay is checked alone, and the report says so. `result.json`
is not checked.
"""

import dataclasses
import itertools
import json
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from moba_env import HARNESS_VERSION
from moba_env._core import RULES_VERSION, Engine
from moba_env.catalog import Catalog
from moba_env.llm.actions import parse_decision
from moba_env.llm.config import decision_ticks, parse_config
from moba_env.llm.errors import ConfigError
from moba_env.llm.runner import AUTO_LEVEL_SOURCE, SOURCE, auto_level

__all__ = ["VerifyReport", "verify_replay"]

# The replay format this reads (`moba_env.llm.record.REPLAY_FORMAT`).
FORMAT = 1
# The ticks between two snapshots.
SNAPSHOT_TICKS = 10
# The sources a command can have: a model's, the skill points the runner spends for a
# model seat, and a bot's.
SOURCES = (SOURCE, AUTO_LEVEL_SOURCE, "bot")


@dataclass
class VerifyReport:
    """What `verify_replay` found: whether the replay verifies, how far it was
    reproduced (`ticks`, the tick of the last snapshot reproduced, and
    `snapshots_checked`, how many were), how many transcript lines were checked against
    it (`None` without a `transcripts` directory beside it), the difference found, if
    any, and `notes`, what was not checked and why."""

    ok: bool
    ticks: int
    snapshots_checked: int
    transcript_lines: int | None
    mismatches: list[str]
    notes: list[str] = field(default_factory=list)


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
    directory = path.parent / "transcripts"
    checked = None
    notes = []
    if directory.is_dir():
        checked = 0
        if mismatch is None:
            reread = replay.harness_version == HARNESS_VERSION
            if not reread:
                notes.append(
                    "transcripts recorded with harness version"
                    f" {_json(replay.harness_version)}, this is {HARNESS_VERSION}: not re-parsed"
                )
            checked, mismatch = _check_transcripts(replay, directory, reread)
    return VerifyReport(
        ok=mismatch is None,
        ticks=replay.ticks,
        snapshots_checked=replay.snapshots,
        transcript_lines=checked,
        mismatches=[] if mismatch is None else [mismatch],
        notes=notes,
    )


def _check_transcripts(replay: "_Replay", directory: Path, reread: bool) -> tuple[int, str | None]:
    """Checks the transcripts in `directory` against `replay`, which verified, reading
    each reply again when `reread`: how many lines were checked, and the first
    difference, if any."""
    assert replay.engine is not None
    catalog = Catalog(replay.engine.catalog())
    unread = {key: list(entries) for key, entries in replay.agent.items()}
    # The ticks of the rounds, each a line in every model seat's transcript; the round an
    # aborted match stopped in, last, may have lines for some seats only.
    end = replay.engine.tick
    rounds = list(range(0, end, replay.interval))
    required = len(rounds)
    if replay.ending == "aborted" and end % replay.interval == 0:
        rounds.append(end)
    checked = 0
    for seat, kind in enumerate(replay.kinds):
        path = directory / f"seat-{seat}.jsonl"
        name = f"transcripts/{path.name}"
        if not path.exists():
            if kind != "bot" and required:
                return checked, f"{name} is missing, and seat {seat}'s round at tick 0 has no line"
            continue
        if kind == "bot":
            return checked, f"{name}: seat {seat} is a bot's, which makes no calls"
        n = 0
        with path.open("rb") as f:
            for n, raw in enumerate(f, 1):
                due = rounds[n - 1] if n <= len(rounds) else None
                mismatch = _check_call(raw, seat, due, catalog, unread, reread)
                if mismatch is not None:
                    return checked, f"{name} line {n}: {mismatch}"
                checked += 1
        if n < required:
            where = f"{name} ends after line {n}" if n else f"{name} is empty"
            return checked, f"{where}, and seat {seat}'s round at tick {rounds[n]} has no line"
    for (seat, tick), entries in sorted(unread.items()):
        if replay.ending == "aborted" and tick == replay.engine.tick:
            continue
        return checked, (
            f"the replay has seat {seat}'s commands at tick {tick}, {_json(entries)},"
            " in no transcript line"
        )
    return checked, None


def _check_call(
    raw: bytes,
    seat: int,
    due: int | None,
    catalog: Catalog,
    unread: dict[tuple[int, int], list[Any]],
    reread: bool,
) -> str | None:
    """Checks the transcript line `raw` of `seat`, which must be of the round at tick
    `due` (`None` past the last round), against the replay's agent commands not yet
    read, `unread`, by seat and tick, and, when `reread`, its reply against its
    decision: `None` when it matches, else the difference."""
    try:
        line = json.loads(raw)
    except (ValueError, RecursionError):
        return "not valid JSON"
    if not isinstance(line, dict):
        return "not a JSON object"
    try:
        tick, recorded, issued = line["tick"], line["decision"], line["issued"]
        if due is None:
            return f"its tick is {_json(tick)}, past the match's rounds"
        if tick != due:
            return f"its tick is {_json(tick)}, and seat {seat}'s next round is at tick {due}"
        if line["timed_out"]:
            if recorded is not None:
                return f"its call timed out, yet it has a decision, {_json(recorded)}"
        elif reread:
            read = dataclasses.asdict(parse_decision(line["text"], seat, catalog))
            # As the transcript has it: JSON, and tuples lists.
            read = json.loads(json.dumps(read))
            if read != recorded:
                keys = [*read, *recorded] if isinstance(recorded, dict) else []
                key = next((k for k in keys if read.get(k) != recorded.get(k)), None)
                if key is None:
                    return f"its decision is {_json(recorded)}, and its text reads as {_json(read)}"
                return (
                    f"its decision's {key} is {_json(recorded.get(key))},"
                    f" and its text reads as {_json(read.get(key))}"
                )
        replayed = unread.pop((seat, tick), [])
    except (KeyError, TypeError, ValueError, RecursionError) as e:
        return f"malformed transcript line: {type(e).__name__}: {e}"
    if issued != replayed:
        return (
            f"it issued {_json(issued)}, and the replay has seat {seat}'s commands at tick"
            f" {tick} as {_json(replayed)}"
        )
    return None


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
        # Each seat's kind, as the header gives it, the ticks between two rounds, and
        # whether the runner spends a model seat's skill points, by its champion's
        # level order.
        self.kinds: list[str] = []
        self.interval = 1
        self.auto_level = False
        self.level_orders: list[list[str]] = []
        # The model seats, in the order the runner plays them in a round, and those whose
        # skill points auto_level has yet to spend at the last round's tick reached, `round`.
        self.models: list[int] = []
        self.round: int | None = None
        self.unleveled: list[int] = []
        # The harness version the header records.
        self.harness_version = HARNESS_VERSION
        # The tick of the last snapshot reproduced, and how many were.
        self.last: int | None = None
        self.snapshots = 0
        # The events checked so far, and those recorded since.
        self.events_checked = 0
        self.events: list[dict[str, Any]] = []
        # `"end"` or `"aborted"` once that line is read.
        self.ending: str | None = None
        # The agent commands, each with its result, by seat and tick.
        self.agent: dict[tuple[int, int], list[dict[str, Any]]] = {}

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
        self.models = [n for n, kind in enumerate(self.kinds) if kind != "bot"]
        self.interval = decision_ticks(config.decision_interval)
        self.auto_level = config.auto_level
        # Every harness records its version, from 1 up to this build's.
        version = line.get("harness_version")
        if type(version) is not int or not 1 <= version <= HARNESS_VERSION:
            shown = (
                f"harness version {_json(version)}"
                if "harness_version" in line
                else "no harness version"
            )
            raise _Mismatch(
                f"recorded with {shown}, which this build never had:"
                f" it is at version {HARNESS_VERSION}"
            )
        self.harness_version = version
        engine = Engine(line["seed"], max_game_secs=line["max_game_secs"])
        catalog = engine.catalog()
        for key in ("map_version", "balance_version"):
            if line[key] != catalog[key]:
                raise _Mismatch(
                    f"recorded with {key} {_json(line[key])}, and this engine's is {catalog[key]}"
                )
        champions = Catalog(catalog)
        self.level_orders = [
            champions.champion(seat["champion"])["level_order"] for seat in catalog["seats"]
        ]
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
        i = 0
        unleveled = self._unleveled(tick)
        # Each model seat's turn in the round, in the runner's order, while the commands
        # last: its own commands, then the skill points auto_level spends after them,
        # spent here again by the runner's rule. The seats past the commands' end spend
        # theirs before the tick is played (`_play_to`).
        while unleveled and i < len(entries):
            seat = unleveled.pop(0)
            while (
                i < len(entries)
                and entries[i]["seat"] == seat
                and entries[i]["source"] != AUTO_LEVEL_SOURCE
            ):
                self._issue(engine, tick, entries[i])
                i += 1
            i = self._level(engine, tick, seat, entries, i)
        for entry in entries[i:]:
            self._issue(engine, tick, entry)
            if unleveled is not None and entry["source"] == SOURCE:
                raise _Mismatch(
                    f"tick {tick}: seat {entry['seat']}'s command {_json(entry['command'])}"
                    " comes after its skill points auto_level spends"
                )

    def _unleveled(self, tick: int) -> list[int] | None:
        """At a round's `tick`, with `auto_level` on, the model seats auto_level has yet
        to spend the skill points of there, in the runner's order; else `None`."""
        if not self.auto_level or tick % self.interval:
            return None
        if self.round != tick:
            self.round, self.unleveled = tick, list(self.models)
        return self.unleveled

    def _level(
        self, engine: Engine, tick: int, seat: int, entries: list[dict[str, Any]], i: int
    ) -> int:
        """Spends `seat`'s skill points at `tick` by the runner's rule (`auto_level`),
        which must log `entries` from the `i`th on: the index past those it logged."""
        auto_level(engine, seat, self.level_orders[seat])
        for again in engine.drain_command_log():
            recorded = entries[i] if i < len(entries) else None
            if again != recorded:
                raise _Mismatch(
                    f"tick {tick}: auto_level spends seat {seat}'s skill points as"
                    f" {_json(again)}, recorded as"
                    f" {'nothing' if recorded is None else _json(recorded)}"
                )
            i += 1
        return i

    def _issue(self, engine: Engine, tick: int, entry: dict[str, Any]) -> None:
        """Issues `entry` again, which must log as recorded, under a source its seat's
        player issues commands under; outside `_commands`' auto_level, none is
        `AUTO_LEVEL_SOURCE`'s."""
        seat, command = entry["seat"], entry["command"]
        what = f"tick {tick}: seat {seat}'s command {_json(command)}"
        try:
            engine.issue(seat, command, source=entry["source"])
        except (TypeError, ValueError) as e:
            raise _Mismatch(f"{what} raised {type(e).__name__}: {e}") from None
        [again] = engine.drain_command_log()
        if again != entry:
            raise _Mismatch(f"{what} logs as {_json(again)}, recorded as {_json(entry)}")
        source, kind = again["source"], self.kinds[again["seat"]]
        if source not in SOURCES:
            raise _Mismatch(
                f'{what} has source {_json(source)}, which is not "agent", "auto_level", or "bot"'
            )
        if (source == "bot") != (kind == "bot"):
            raise _Mismatch(
                f"{what} has source {_json(source)}, and the header says seat"
                f" {again['seat']} is {_json(kind)}"
            )
        if source == AUTO_LEVEL_SOURCE:
            if not self.auto_level:
                raise _Mismatch(
                    f'{what} has source "auto_level", and the header\'s config has it off'
                )
            raise _Mismatch(f"{what} is not one auto_level spends for seat {seat} at tick {tick}")
        if source == SOURCE:
            issued = {"command": again["command"], "result": again["result"]}
            self.agent.setdefault((again["seat"], tick), []).append(issued)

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

    def _play_to(self, engine: Engine, tick: int, what: str) -> None:
        """Plays on to `tick`. Before playing a round's tick, the model seats whose turn
        the commands there did not reach spend their skill points, by the runner's rule,
        and must spend none, as the replay has none for them. Only a match aborted at a
        round's tick, in its round, can have stopped before their turns, so that tick is
        never played."""
        if tick < engine.tick:
            raise _Mismatch(f"{what} comes after tick {engine.tick}")
        while engine.tick < tick and engine.outcome is None:
            here = engine.tick
            unleveled = self._unleveled(here)
            while unleveled:
                self._level(engine, here, unleveled.pop(0), [], 0)
            # On to the next round's tick at most, to spend the skill points there first.
            ahead = (here // self.interval + 1) * self.interval if self.auto_level else tick
            engine.advance(min(tick, ahead) - here)
        if engine.tick != tick:
            raise _Mismatch(f"the game ends at tick {engine.tick}, before {what}")


def _check_stats(engine: Engine, stats: list[dict[str, Any]], where: str) -> None:
    """Checks each seat's recorded `stats` against the engine's."""
    for seat, (mine, recorded) in enumerate(itertools.zip_longest(engine.seat_stats(), stats)):
        if mine != recorded:
            raise _Mismatch(
                f"{where}: seat {seat}'s stats replay as {_json(mine)},"
                f" recorded as {_json(recorded)}"
            )


def _json(value: Any) -> str:
    return json.dumps(value, separators=(",", ":"))


def _hex(value: Any) -> str:
    return f"{value:#018x}" if isinstance(value, int) else _json(value)
