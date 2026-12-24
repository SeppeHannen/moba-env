"""`FileRecorder`: a match written to disk as it is played, one directory per match.

- `config.toml`: the config as it was read.
- `replay.jsonl`: one JSON object per line, each with a `type`. First the `header`
  (`format`, `seed`, `max_game_secs`, `rules_version`, `map_version`,
  `balance_version`, `engine_version`, `harness_version` (`moba_env.HARNESS_VERSION`),
  `config` as the TOML text, and `seats`, each
  seat's `kind` and `label`); then, in the order they come, `commands` (a `tick` and the command log
  `entries` issued on it, in issue order), `event` (`tick`, `event`), and `snapshot`
  (`Engine.snapshot()`, at tick 0, every 10 ticks, and at the game's end); and last
  `end` (`outcome`) or, when the match did not finish, `aborted` (`reason` and the
  `tick`, after the commands and events not yet written), each with `seat_stats`
  (`Engine.seat_stats()`, which count the commands issued and rejected).
  `moba_env.replay.verify_replay` plays it again.
- `transcripts/seat-<n>.system.txt`, the system prompt of each seat a model plays,
  and `transcripts/seat-<n>.jsonl`, one line per call of it: `tick`, `game_secs`,
  `user_message`, the reply's `text` and `reasoning`, the `provider` and `model` that
  served it as the response names them (`None` when it names none), `usage`
  (`prompt_tokens`, `cached_tokens`, `completion_tokens`, `reasoning_tokens`),
  `latency_s`, `attempts`, `slept_attempts` and `failed_attempts` (the attempts dropped
  before it, because the machine slept during each or its provider failed each, with
  each one's `provider`, `model`, `usage`, `latency_s`, `attempts`, `error`, and
  `timed_out`), the reply's `finish_reason`,
  `error`, `timed_out`, the parsed `decision` (`None` without a reply), and `issued`,
  each command issued from it with its result.
- `result.json`: the match's result (`run_match`), once it finishes or aborts.

Every line is flushed as it is written and `result.json` is replaced whole, so a match
stopped midway leaves files that parse line by line (only a process killed in the
middle of a write can leave its last line cut short). JSON escapes every character
beyond ASCII, so a model's text, whatever it holds (unpaired surrogates included),
is written as valid JSON and never fails to encode.
"""

import dataclasses
import itertools
import json
from collections.abc import Mapping, Sequence
from pathlib import Path
from typing import Any, Final, TextIO

import msgspec

from moba_env import HARNESS_VERSION
from moba_env import recording as wire
from moba_env._core import Engine, __version__
from moba_env.catalog import Catalog
from moba_env.llm.adapter import Completion
from moba_env.llm.config import MatchConfig
from moba_env.llm.runner import CallRecord

__all__ = ["REPLAY_FORMAT", "FileRecorder"]

# The `format` of the replay header: bumped whenever a line's layout changes.
REPLAY_FORMAT: Final = 1


class FileRecorder:
    """A `Recorder` that writes the match into `out_dir`, creating it. A directory
    that is not empty raises `FileExistsError`, so no match overwrites another."""

    out_dir: Path

    def __init__(self, out_dir: Path) -> None:
        """Reserve an empty output directory for the match."""
        out_dir.mkdir(parents=True, exist_ok=True)
        if any(out_dir.iterdir()):
            raise FileExistsError(f"{out_dir} is not empty")
        self.out_dir = out_dir
        self._engine: Engine | None = None
        self._replay: TextIO | None = None
        self._transcripts: dict[int, TextIO] = {}
        # The engine's events written so far.
        self._events_written = 0

    def start(self, config: MatchConfig, catalog: Catalog, engine: Engine) -> None:
        """Save the configuration and open the replay with its match header."""
        self._engine = engine
        (self.out_dir / "config.toml").write_text(config.source_text, encoding="utf-8")
        (self.out_dir / "transcripts").mkdir()
        self._replay = _open(self.out_dir / "replay.jsonl")
        self._write(
            wire.Header(
                format=REPLAY_FORMAT,
                seed=config.seed,
                max_game_secs=config.max_game_secs,
                rules_version=catalog.raw["rules_version"],
                map_version=catalog.raw["map_version"],
                balance_version=catalog.raw["balance_version"],
                engine_version=__version__,
                harness_version=HARNESS_VERSION,
                config=config.source_text,
                seats=[wire.Participant(seat.kind, seat.label) for seat in config.seats],
            )
        )

    def commands(self, entries: Sequence[Mapping[str, object]]) -> None:
        """Record commands in issue order, grouped by game tick."""
        commands = msgspec.convert(entries, list[wire.Entry])
        for tick, issued in itertools.groupby(commands, key=lambda entry: entry.tick):
            self._write(wire.Commands(tick, list(issued)))

    def events(self, entries: Sequence[Mapping[str, object]]) -> None:
        """Record the new match events and track how many have been saved."""
        for entry in entries:
            self._write(msgspec.convert(entry, wire.Event))
            self._events_written += 1

    def snapshot(self, snap: Mapping[str, object]) -> None:
        """Save a checkpoint of the full game state."""
        self._write(msgspec.convert(snap, wire.Snapshot))

    def call(self, seat: int, record: CallRecord) -> None:
        """Append one model decision and its issued commands to the seat’s transcript."""
        transcript = self._transcripts.get(seat)
        if transcript is None:
            path = self.out_dir / "transcripts" / f"seat-{seat}"
            # Like the JSON lines, the prompt cannot fail to encode.
            path.with_suffix(".system.txt").write_text(
                record.system_prompt, encoding="utf-8", errors="backslashreplace"
            )
            transcript = self._transcripts[seat] = _open(path.with_suffix(".jsonl"))
        completion = record.completion
        decision = record.decision
        _write_line(
            transcript,
            {
                "tick": record.tick,
                "game_secs": record.game_secs,
                "user_message": record.user_message,
                "text": completion.text,
                "reasoning": completion.reasoning,
                "provider": completion.provider,
                "model": completion.model,
                "usage": _usage(completion),
                "latency_s": completion.latency_s,
                "attempts": completion.attempts,
                "slept_attempts": [_dropped(attempt) for attempt in record.slept],
                "failed_attempts": [_dropped(attempt) for attempt in record.failed],
                "finish_reason": completion.finish_reason,
                "error": completion.error,
                "timed_out": completion.timed_out,
                "decision": None if decision is None else dataclasses.asdict(decision),
                "issued": record.issued,
            },
        )

    def notice(self, text: str) -> None:
        """Keeps nothing: a notice is for the console."""

    def finish(self, result: dict[str, Any]) -> None:
        # `result.json` first: should the end line fail, `abort` rewrites it, so the
        # result and the replay never disagree on how the match ended.
        """Save the match result and close the completed replay."""
        self._write_result(result)
        engine = self._engine
        assert engine is not None
        self._write(
            wire.End(
                msgspec.convert(engine.outcome, wire.Outcome),
                msgspec.convert(engine.seat_stats(), list[wire.SeatStats]),
            )
        )
        self._close()

    def abort(self, reason: str, result: dict[str, Any]) -> None:
        """Save the interrupted match and report any failures to finalize its files."""
        failures: list[Exception] = []
        try:
            self._write_result(result)
        except Exception as e:  # noqa: BLE001 - raised below, once the rest is tried
            failures.append(e)
        # `start` may have failed before the replay was opened.
        engine = self._engine
        if self._replay is not None and engine is not None:
            try:
                # What the round or step the match stopped in issued and played,
                # which never reached `commands` or `events`.
                self.commands(engine.drain_command_log())
                self.events(engine.events(self._events_written))
                stats = engine.seat_stats()
                self._write(
                    wire.Aborted(reason, engine.tick, msgspec.convert(stats, list[wire.SeatStats]))
                )
            except Exception as e:  # noqa: BLE001 - raised below, once the files are closed
                failures.append(e)
        try:
            self._close()
        except Exception as e:  # noqa: BLE001 - raised below, after the first
            failures.append(e)
        if failures:
            raise failures[0]

    def _write(self, line: wire.Record) -> None:
        """Append a typed record to the active replay."""
        assert self._replay is not None, "FileRecorder.start was not called"
        _write_line(self._replay, msgspec.to_builtins(line))

    def _write_result(self, result: dict[str, Any]) -> None:
        """Replace the match result file with a complete result."""
        path = self.out_dir / "result.json"
        part = path.with_name("result.json.part")
        try:
            part.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
        except OSError:
            # A part cut short by a full disk is no result.
            part.unlink(missing_ok=True)
            raise
        part.replace(path)

    def _close(self) -> None:
        """Close every open match file and report the first failure."""
        files = [f for f in [self._replay, *self._transcripts.values()] if f is not None]
        self._replay, self._transcripts = None, {}
        failure = None
        for f in files:
            try:
                f.close()
            except OSError as e:
                failure = failure or e
        if failure is not None:
            raise failure


def _dropped(attempt: Completion) -> dict[str, Any]:
    """Describe an unsuccessful model call for the transcript."""
    return {
        "provider": attempt.provider,
        "model": attempt.model,
        "usage": _usage(attempt),
        "latency_s": attempt.latency_s,
        "attempts": attempt.attempts,
        "error": attempt.error,
        "timed_out": attempt.timed_out,
    }


def _usage(completion: Completion) -> dict[str, int | None]:
    """Return the token counts reported for a model response."""
    return {
        "prompt_tokens": completion.prompt_tokens,
        "cached_tokens": completion.cached_tokens,
        "completion_tokens": completion.completion_tokens,
        "reasoning_tokens": completion.reasoning_tokens,
    }


def _open(path: Path) -> TextIO:
    """Create a new text file without overwriting existing match data."""
    return path.open("x", encoding="utf-8")


def _write_line(f: TextIO, line: dict[str, Any]) -> None:
    """Append and flush a single JSON record."""
    f.write(json.dumps(line, separators=(",", ":")) + "\n")
    f.flush()
