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
from collections.abc import Iterator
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
    """Check whether replaying the recorded commands produces the same match."""
    simulation = _MatchSimulation()
    first_difference = simulation.compare_with_recorded_match(path)

    transcripts = path.parent / "transcripts"
    transcript_lines_checked = None
    notes = []
    if transcripts.is_dir():
        transcript_lines_checked = 0
        if first_difference is None:
            reparse_replies = simulation.harness_version == HARNESS_VERSION
            if not reparse_replies:
                notes.append(
                    "transcripts recorded with harness version"
                    f" {_format_json(simulation.harness_version)}, this is {HARNESS_VERSION}: not re-parsed"
                )
            transcript_lines_checked, first_difference = (
                _compare_player_decisions_with_replayed_commands(
                    simulation, transcripts, reparse_replies
                )
            )
    return VerifyReport(
        ok=first_difference is None,
        ticks=simulation.ticks,
        snapshots_checked=simulation.snapshots,
        transcript_lines=transcript_lines_checked,
        mismatches=[] if first_difference is None else [first_difference],
        notes=notes,
    )


def _compare_player_decisions_with_replayed_commands(
    simulation: "_MatchSimulation", directory: Path, reparse_replies: bool
) -> tuple[int, str | None]:
    """Return the number of verified transcript lines and the first mismatch, if any."""
    assert simulation.engine is not None
    catalog = Catalog(simulation.engine.catalog())
    unread = {key: list(entries) for key, entries in simulation.agent.items()}
    # The ticks of the rounds, each a line in every model seat's transcript; the round an
    # aborted match stopped in, last, may have lines for some seats only.
    end = simulation.engine.tick
    rounds = list(range(0, end, simulation.interval))
    required = len(rounds)
    if simulation.ending == "aborted" and end % simulation.interval == 0:
        rounds.append(end)
    transcript_lines_checked = 0
    for seat, kind in enumerate(simulation.kinds):
        path = directory / f"seat-{seat}.jsonl"
        name = f"transcripts/{path.name}"
        if not path.exists():
            if kind != "bot" and required:
                return (
                    transcript_lines_checked,
                    f"{name} is missing, and seat {seat}'s round at tick 0 has no line",
                )
            continue
        if kind == "bot":
            return transcript_lines_checked, f"{name}: seat {seat} is a bot's, which makes no calls"
        line_number = 0
        with path.open("rb") as stream:
            for line_number, encoded_line in enumerate(stream, 1):
                expected_tick = rounds[line_number - 1] if line_number <= len(rounds) else None
                mismatch = _verify_transcript_line(
                    encoded_line, seat, expected_tick, catalog, unread, reparse_replies
                )
                if mismatch is not None:
                    return transcript_lines_checked, f"{name} line {line_number}: {mismatch}"
                transcript_lines_checked += 1
        if line_number < required:
            where = f"{name} ends after line {line_number}" if line_number else f"{name} is empty"
            return (
                transcript_lines_checked,
                f"{where}, and seat {seat}'s round at tick {rounds[line_number]} has no line",
            )
    for (seat, tick), entries in sorted(unread.items()):
        if simulation.ending == "aborted" and tick == simulation.engine.tick:
            continue
        return transcript_lines_checked, (
            f"the replay has seat {seat}'s commands at tick {tick}, {_format_json(entries)},"
            " in no transcript line"
        )
    return transcript_lines_checked, None


def _verify_transcript_line(
    encoded_line: bytes,
    seat: int,
    expected_tick: int | None,
    catalog: Catalog,
    unread: dict[tuple[int, int], list[Any]],
    reparse_replies: bool,
) -> str | None:
    """Return the first difference between a transcript entry and the replayed decisions."""
    try:
        line = json.loads(encoded_line)
    except (ValueError, RecursionError):
        return "not valid JSON"
    if not isinstance(line, dict):
        return "not a JSON object"
    try:
        tick, recorded, issued = line["tick"], line["decision"], line["issued"]
        if expected_tick is None:
            return f"its tick is {_format_json(tick)}, past the match's rounds"
        if tick != expected_tick:
            return f"its tick is {_format_json(tick)}, and seat {seat}'s next round is at tick {expected_tick}"
        if line["timed_out"]:
            if recorded is not None:
                return f"its call timed out, yet it has a decision, {_format_json(recorded)}"
        elif reparse_replies:
            read = dataclasses.asdict(parse_decision(line["text"], seat, catalog))
            # As the transcript has it: JSON, and tuples lists.
            read = json.loads(json.dumps(read))
            if read != recorded:
                keys = [*read, *recorded] if isinstance(recorded, dict) else []
                key = next((k for k in keys if read.get(k) != recorded.get(k)), None)
                if key is None:
                    return f"its decision is {_format_json(recorded)}, and its text reads as {_format_json(read)}"
                return (
                    f"its decision's {key} is {_format_json(recorded.get(key))},"
                    f" and its text reads as {_format_json(read.get(key))}"
                )
        replayed = unread.pop((seat, tick), [])
    except (KeyError, TypeError, ValueError, RecursionError) as e:
        return f"malformed transcript line: {type(e).__name__}: {e}"
    if issued != replayed:
        return (
            f"it issued {_format_json(issued)}, and the replay has seat {seat}'s commands at tick"
            f" {tick} as {_format_json(replayed)}"
        )
    return None


class _Mismatch(Exception):
    """The replay differs from what the engine plays, as the message says."""


def _read_match_records(path: Path) -> Iterator[tuple[int, dict[str, Any]]]:
    """Read match records in play order, retaining the source line for each comparison."""
    with path.open("rb") as recording:
        for line_number, encoded_line in enumerate(recording, 1):
            try:
                record = json.loads(encoded_line)
            except (ValueError, RecursionError) as error:
                raise _Mismatch(f"line {line_number}: not valid JSON") from error
            if not isinstance(record, dict):
                raise _Mismatch(f"line {line_number}: not a JSON object")
            if "type" not in record:
                raise _Mismatch(f"line {line_number}: a line without a type")
            yield line_number, record


class _MatchSimulation:
    """Recreate a match from its initial settings and recorded player commands."""

    def __init__(self) -> None:
        """Start verification with no recorded header or confirmed snapshots."""
        self.engine: Engine | None = None
        # Each seat's kind, as the header gives it, the ticks between two rounds, and
        # whether the runner spends a model seat's skill points, by its champion's
        # level order.
        self.kinds: list[str] = []
        self.interval: int = 1
        self.auto_level: bool = False
        self.level_orders: list[list[str]] = []
        # The model seats, in the order the runner plays them in a round, and those whose
        # skill points auto_level has yet to spend at the last round's tick reached, `round`.
        self.models: list[int] = []
        self.round: int | None = None
        self.unleveled: list[int] = []
        # The harness version the header records.
        self.harness_version: int = HARNESS_VERSION
        # The tick of the last snapshot reproduced, and how many were.
        self.last: int | None = None
        self.snapshots: int = 0
        # The events checked so far, and those recorded since.
        self.events_checked: int = 0
        self.events: list[dict[str, Any]] = []
        # `"end"` or `"aborted"` once that line is read.
        self.ending: str | None = None
        # The agent commands, each with its result, by seat and tick.
        self.agent: dict[tuple[int, int], list[dict[str, Any]]] = {}

    @property
    def ticks(self) -> int:
        """Return the tick of the last verified snapshot, or zero before the first."""
        return 0 if self.last is None else self.last

    def compare_with_recorded_match(self, path: Path) -> str | None:
        """Replay the commands and return the first difference in state, events or outcome."""
        line_number = 0
        try:
            for line_number, record in _read_match_records(path):
                self._reproduce_recorded_play(record, line_number)
        except _Mismatch as difference:
            return str(difference)
        if line_number == 0:
            return "the replay is empty"
        if self.ending is None:
            return f"the replay stops after line {line_number} without an end or aborted line"
        return None

    def _reproduce_recorded_play(self, record: dict[str, Any], line_number: int) -> None:
        """Trace a simulation difference or malformed record to its source line."""
        try:
            self._apply_match_record(record)
        except _Mismatch as difference:
            raise _Mismatch(f"line {line_number}: {difference}") from difference
        except (KeyError, TypeError, ValueError, RecursionError) as error:
            raise _Mismatch(
                f"line {line_number}: malformed {record['type']} line: {type(error).__name__}: {error}"
            ) from error

    def _apply_match_record(self, record: dict[str, Any]) -> None:
        """Run recorded commands and compare their effects at checkpoints and match end."""
        kind = record["type"]
        if self.engine is None:
            if kind != "header":
                raise _Mismatch(
                    f"the replay starts with a {_format_json(kind)} line, not its header"
                )
            self.engine = self._create_engine_from_header(record)
        elif self.ending is not None:
            raise _Mismatch(f"a {_format_json(kind)} line after the {self.ending} line")
        elif kind == "header":
            raise _Mismatch("a second header")
        elif kind == "commands":
            self._replay_commands(self.engine, record["tick"], record["entries"])
        elif kind == "event":
            self.events.append({"tick": record["tick"], "event": record["event"]})
        elif kind == "snapshot":
            self._verify_snapshot(self.engine, {k: v for k, v in record.items() if k != "type"})
        elif kind == "end":
            self._verify_match_result(self.engine, record["outcome"], record["seat_stats"])
        elif kind == "aborted":
            self._verify_interrupted_match(
                self.engine, record["tick"], record["reason"], record["seat_stats"]
            )
        else:
            raise _Mismatch(f"unknown line type {_format_json(kind)}")

    def _create_engine_from_header(self, line: dict[str, Any]) -> Engine:
        """Validate the match settings and create the engine that will replay the match."""
        if line["format"] != FORMAT:
            raise _Mismatch(f"replay format {_format_json(line['format'])}, not {FORMAT}")
        if line["rules_version"] != RULES_VERSION:
            raise _Mismatch(
                f"recorded with rules version {_format_json(line['rules_version'])},"
                f" this engine is {RULES_VERSION}"
            )
        try:
            config = parse_config(line["config"])
        except ConfigError as e:
            raise _Mismatch(f"the header's config does not parse: {e}") from None
        for key, value in (("seed", config.seed), ("max_game_secs", config.max_game_secs)):
            if line[key] != value:
                raise _Mismatch(
                    f"the header's {key} is {_format_json(line[key])}, its config's {value}"
                )
        seats = [{"kind": seat.kind, "label": seat.label} for seat in config.seats]
        pairs = itertools.zip_longest(line["seats"], seats)
        for n, (seat, configured) in enumerate(pairs):
            if seat != configured:
                raise _Mismatch(
                    f"the header's seat {n} is {_format_json(seat)}, its config's {_format_json(configured)}"
                )
        self.kinds = [seat["kind"] for seat in seats]
        self.models = [n for n, kind in enumerate(self.kinds) if kind != "bot"]
        self.interval = decision_ticks(config.decision_interval)
        self.auto_level = config.auto_level
        # Every harness records its version, from 1 up to this build's.
        version = line.get("harness_version")
        if type(version) is not int or not 1 <= version <= HARNESS_VERSION:
            shown = (
                f"harness version {_format_json(version)}"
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
                    f"recorded with {key} {_format_json(line[key])}, and this engine's is {catalog[key]}"
                )
        champions = Catalog(catalog)
        self.level_orders = [
            champions.champion(seat["champion"])["level_order"] for seat in catalog["seats"]
        ]
        return engine

    def _replay_commands(self, engine: Engine, tick: int, entries: list[dict[str, Any]]) -> None:
        """Reproduce the commands and automatic skill upgrades for one tick in recorded order."""
        record_description = f"the commands line at tick {tick}"
        if tick < engine.tick:
            raise _Mismatch(f"{record_description} comes after tick {engine.tick}")
        if engine.outcome is not None:
            raise _Mismatch(f"commands at tick {tick}, after the game's end")
        # Checked before playing on, so a commands line plays fewer than 10 ticks.
        expected_snapshot_tick = tick // SNAPSHOT_TICKS * SNAPSHOT_TICKS
        if self.last != expected_snapshot_tick:
            raise _Mismatch(
                f"no snapshot at tick {expected_snapshot_tick}, before the commands at tick {tick}"
            )
        self._advance_to_tick(engine, tick, record_description)
        command_index = 0
        pending_seats = self._seats_awaiting_skill_points(tick)
        # Each model seat's turn in the round, in the runner's order, while the commands
        # last: its own commands, then the skill points auto_level spends after them,
        # spent here again by the runner's rule. The seats past the commands' end spend
        # theirs before the tick is played (`_advance_to_tick`).
        while pending_seats and command_index < len(entries):
            seat = pending_seats.pop(0)
            while (
                command_index < len(entries)
                and entries[command_index]["seat"] == seat
                and entries[command_index]["source"] != AUTO_LEVEL_SOURCE
            ):
                self._replay_command(engine, tick, entries[command_index])
                command_index += 1
            command_index = self._verify_automatic_skill_upgrades(
                engine, tick, seat, entries, command_index
            )
        for entry in entries[command_index:]:
            self._replay_command(engine, tick, entry)
            if pending_seats is not None and entry["source"] == SOURCE:
                raise _Mismatch(
                    f"tick {tick}: seat {entry['seat']}'s command {_format_json(entry['command'])}"
                    " comes after its skill points auto_level spends"
                )

    def _seats_awaiting_skill_points(self, tick: int) -> list[int] | None:
        """Return seats still due automatic upgrades, or None outside an upgrade round."""
        if not self.auto_level or tick % self.interval:
            return None
        if self.round != tick:
            self.round, self.unleveled = tick, list(self.models)
        return self.unleveled

    def _verify_automatic_skill_upgrades(
        self,
        engine: Engine,
        tick: int,
        seat: int,
        entries: list[dict[str, Any]],
        command_index: int,
    ) -> int:
        """Verify one seat’s automatic upgrades and return the next command index."""
        auto_level(engine, seat, self.level_orders[seat])
        for replayed_command in engine.drain_command_log():
            recorded = entries[command_index] if command_index < len(entries) else None
            if replayed_command != recorded:
                raise _Mismatch(
                    f"tick {tick}: auto_level spends seat {seat}'s skill points as"
                    f" {_format_json(replayed_command)}, recorded as"
                    f" {'nothing' if recorded is None else _format_json(recorded)}"
                )
            command_index += 1
        return command_index

    def _replay_command(self, engine: Engine, tick: int, entry: dict[str, Any]) -> None:
        """Reissue one command and verify its recorded result and source."""
        seat, command = entry["seat"], entry["command"]
        command_description = f"tick {tick}: seat {seat}'s command {_format_json(command)}"
        try:
            engine.issue(seat, command, source=entry["source"])
        except (TypeError, ValueError) as e:
            raise _Mismatch(f"{command_description} raised {type(e).__name__}: {e}") from None
        [replayed_command] = engine.drain_command_log()
        if replayed_command != entry:
            raise _Mismatch(
                f"{command_description} logs as {_format_json(replayed_command)}, recorded as {_format_json(entry)}"
            )
        source, kind = replayed_command["source"], self.kinds[replayed_command["seat"]]
        if source not in SOURCES:
            raise _Mismatch(
                f'{command_description} has source {_format_json(source)}, which is not "agent", "auto_level", or "bot"'
            )
        if (source == "bot") != (kind == "bot"):
            raise _Mismatch(
                f"{command_description} has source {_format_json(source)}, and the header says seat"
                f" {replayed_command['seat']} is {_format_json(kind)}"
            )
        if source == AUTO_LEVEL_SOURCE:
            if not self.auto_level:
                raise _Mismatch(
                    f'{command_description} has source "auto_level", and the header\'s config has it off'
                )
            raise _Mismatch(
                f"{command_description} is not one auto_level spends for seat {seat} at tick {tick}"
            )
        if source == SOURCE:
            issued = {"command": replayed_command["command"], "result": replayed_command["result"]}
            self.agent.setdefault((replayed_command["seat"], tick), []).append(issued)

    def _verify_snapshot(self, engine: Engine, recorded_snapshot: dict[str, Any]) -> None:
        """Compare the simulated state and recent events with the recorded checkpoint."""
        tick = recorded_snapshot["tick"]
        expected_snapshot_tick = 0 if self.last is None else self.last + SNAPSHOT_TICKS
        # Only the game's end comes between two ticks of the grid.
        if not (
            tick == expected_snapshot_tick
            or self.last is not None
            and self.last < tick < expected_snapshot_tick
        ):
            raise _Mismatch(
                f"no snapshot at tick {expected_snapshot_tick}, before the one at tick {tick}"
            )
        self._advance_to_tick(engine, tick, f"the snapshot at tick {tick}")
        simulated_snapshot = engine.snapshot()
        if simulated_snapshot["hash"] != recorded_snapshot["hash"]:
            raise _Mismatch(
                f"tick {tick}: the state hash is {simulated_snapshot['hash']:#018x},"
                f" recorded as {_format_state_hash(recorded_snapshot['hash'])}"
            )
        if simulated_snapshot != recorded_snapshot:
            raise _Mismatch(
                f"tick {tick}: the snapshot differs from the recorded one, its hash the same"
            )
        if tick != expected_snapshot_tick and engine.outcome is None:
            raise _Mismatch(f"a snapshot at tick {tick}, off the grid, before the game's end")
        self._verify_recorded_events(engine, tick)
        self.last = tick
        self.snapshots += 1

    def _verify_recorded_events(self, engine: Engine, tick: int) -> None:
        """Verify all events since the previous checkpoint and clear the pending events."""
        events = engine.events(self.events_checked)
        pairs = itertools.zip_longest(events, self.events)
        for event_index, (event, recorded) in enumerate(pairs, self.events_checked):
            if event != recorded:
                raise _Mismatch(
                    f"tick {tick}: event {event_index} replays as {_format_json(event)},"
                    f" recorded as {_format_json(recorded)}"
                )
        self.events_checked += len(events)
        self.events = []

    def _verify_match_result(
        self, engine: Engine, outcome: dict[str, Any], stats: list[dict[str, Any]]
    ) -> None:
        """Confirm the winner, ending tick and final statistics for every seat."""
        if engine.outcome is None:
            raise _Mismatch(f"an end line at tick {engine.tick}, where the game has not ended")
        if engine.outcome != outcome:
            raise _Mismatch(
                f"the outcome is {_format_json(engine.outcome)}, recorded as {_format_json(outcome)}"
            )
        _verify_seat_statistics(engine, stats, "the end")
        self.ending = "end"

    def _verify_interrupted_match(
        self, engine: Engine, tick: int, reason: str, stats: list[dict[str, Any]]
    ) -> None:
        """Verify the events and seat statistics up to the interruption."""
        if not isinstance(reason, str):
            raise _Mismatch(f"the aborted line's reason is {_format_json(reason)}, not text")
        record_description = f"the aborted line at tick {tick}"
        if tick < engine.tick:
            raise _Mismatch(f"{record_description} comes after tick {engine.tick}")
        expected_snapshot_tick = 0 if self.last is None else self.last + SNAPSHOT_TICKS
        if tick > expected_snapshot_tick:
            raise _Mismatch(
                f"no snapshot at tick {expected_snapshot_tick}, before {record_description}"
            )
        self._advance_to_tick(engine, tick, record_description)
        self._verify_recorded_events(engine, tick)
        _verify_seat_statistics(engine, stats, "the aborted line")
        self.ending = "aborted"

    def _advance_to_tick(self, engine: Engine, tick: int, record_description: str) -> None:
        """Advance the simulation to the requested tick, completing scheduled skill upgrades."""
        if tick < engine.tick:
            raise _Mismatch(f"{record_description} comes after tick {engine.tick}")
        while engine.tick < tick and engine.outcome is None:
            current_tick = engine.tick
            pending_seats = self._seats_awaiting_skill_points(current_tick)
            while pending_seats:
                self._verify_automatic_skill_upgrades(
                    engine, current_tick, pending_seats.pop(0), [], 0
                )
            # On to the next round's tick at most, to spend the skill points there first.
            next_round_tick = (
                (current_tick // self.interval + 1) * self.interval if self.auto_level else tick
            )
            engine.advance(min(tick, next_round_tick) - current_tick)
        if engine.tick != tick:
            raise _Mismatch(f"the game ends at tick {engine.tick}, before {record_description}")


def _verify_seat_statistics(
    engine: Engine, stats: list[dict[str, Any]], record_description: str
) -> None:
    """Compare each seat’s recorded statistics with the simulated match."""
    for seat, (simulated, recorded) in enumerate(itertools.zip_longest(engine.seat_stats(), stats)):
        if simulated != recorded:
            raise _Mismatch(
                f"{record_description}: seat {seat}'s stats replay as {_format_json(simulated)},"
                f" recorded as {_format_json(recorded)}"
            )


def _format_json(value: Any) -> str:
    """Return a compact JSON representation for mismatch reports."""
    return json.dumps(value, separators=(",", ":"))


def _format_state_hash(value: Any) -> str:
    """Format a state hash for comparison, preserving malformed values in diagnostics."""
    return f"{value:#018x}" if isinstance(value, int) else _format_json(value)
