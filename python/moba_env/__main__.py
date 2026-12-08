"""`moba-env`, the command line: play a match from its config, or verify a replay.

    moba-env run CONFIG --out DIR [--no-preflight]
    moba-env verify REPLAY

`run` plays the match the TOML file CONFIG describes (`moba_env.llm.config`) and writes
it into DIR (`moba_env.llm.record.FileRecorder`). It says first how many endpoints the
preflight checks, if it checks any, then prints a row every game minute and at the end
(the game time, each team's kills and enemy structures destroyed, and, when a model
plays, the decisions models have made so far, those whose call timed out or, apart from
them, timed out after getting an HTTP 429, or a 402 with a `Retry-After` header, on any
HTTP attempt of the attempt that counts, the failed calls made again, and the replies
that could not be read or were cut at the output token cap), then the result and a
table of the seats.
`verify` plays a replay again (`moba_env.replay.verify_replay`) and says whether it
reproduces the match, and its transcripts too when they sit beside it, or that there
were none.

Both exit with 0 when all is well. They exit with 1 and a one-line message on stderr
for a config that cannot be played, a failed preflight, an out path that is a file or a
directory that is not empty, a match aborted because its model calls were refused or
kept failing (DIR then holds it so far, and `result.json` says why) or because DIR
could not be written, as on a full disk, or a replay that does not verify. Ctrl-C,
SIGTERM, or SIGHUP aborts a match, which leaves DIR holding it so far (`result.json`
says `aborted`, and the replay verifies), and exits with 128 plus the signal's number:
130, 143, or 129. Should recording the abort fail too, the message says so rather
than that DIR holds the match. A signal that comes once the match has ended leaves it
ended, and says so. A signal the process was started ignoring, as `nohup` ignores SIGHUP, stays
ignored. Output nothing reads any more, as under `| head`, stops being printed, and
the match plays on.
"""

import argparse
import asyncio
import os
import signal
import sys
from collections.abc import Callable, Sequence
from pathlib import Path
from typing import Any

from moba_env._core import TICKS_PER_SEC, Engine
from moba_env.catalog import Catalog
from moba_env.llm.config import TEAMS, MatchConfig, load_config
from moba_env.llm.errors import ConfigError, EndpointError, PreflightError
from moba_env.llm.players import SLEEP_GAP_S, Clocks, endpoints
from moba_env.llm.record import FileRecorder
from moba_env.llm.runner import CallRecord, Recorder, run_match
from moba_env.replay import verify_replay

__all__ = ["main"]

# The exit codes besides 0; a signal that stops a run exits with 128 plus its number.
FAILED = 1
INTERRUPTED = 128 + signal.SIGINT
# The signals besides Ctrl-C's that abort a match as it does.
STOP_SIGNALS = (signal.SIGTERM, signal.SIGHUP)
MINUTE_TICKS = 60 * TICKS_PER_SEC
# What the model seats' decisions came to, as the progress rows and the summary count
# them: the decisions, those whose call timed out or, apart from them, timed out after
# getting an HTTP 429, or a 402 with a `Retry-After` header, on any HTTP attempt of the
# attempt that counts, the failed calls made again, and the replies that could not be
# read or were cut at the output token cap.
PROGRESS_COUNTS = ["decisions", "timeouts", "rate-limited", "failed", "invalid", "capped"]


class _Failure(Exception):
    """What stops the command: the message to exit with `FAILED` on."""


class _Stopper:
    """A handler for `STOP_SIGNALS` that does what `asyncio.run` does on Ctrl-C: the first
    signal cancels the match's task, `task`, which aborts the match. Installed around
    the whole of `asyncio.run`, it also keeps a signal that comes before the task starts
    or after it is done in `received`."""

    def __init__(self) -> None:
        self.received: signal.Signals | None = None
        self.task: asyncio.Task[Any] | None = None
        self.loop: asyncio.AbstractEventLoop | None = None

    def __call__(self, signum: int, _frame: object) -> None:
        if self.received is None:
            self.received = signal.Signals(signum)
        task, loop = self.task, self.loop
        if task is not None and loop is not None and not task.done():
            # A signal handler runs even while a bot match plays on without waiting; the
            # loop is woken should it be waiting.
            task.cancel()
            loop.call_soon_threadsafe(lambda: None)


def main(argv: Sequence[str] | None = None, *, clocks: Clocks | None = None) -> int:
    """Runs the command `argv` (the process's arguments when `None`) and returns its exit
    code. A match is timed on `clocks` (`time.time` and `time.monotonic` when `None`)."""
    args = _parser().parse_args(argv)
    try:
        if args.command == "run":
            clocks = Clocks() if clocks is None else clocks
            return _run(args.config, args.out, clocks, preflight=not args.no_preflight)
        return _verify(args.replay)
    except _Failure as e:
        _say(f"error: {e}", err=True)
        return FAILED
    except KeyboardInterrupt:
        # Before a match starts, or while a replay is verified.
        _say("interrupted", err=True)
        return INTERRUPTED


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="moba-env", description="Play language-model matches and verify their replays."
    )
    commands = parser.add_subparsers(dest="command", metavar="COMMAND", required=True)
    run = commands.add_parser(
        "run",
        help="play a match and write it into a directory",
        description="Play the match a config describes and write it into a directory.",
    )
    run.add_argument("config", type=Path, metavar="CONFIG", help="the match config, a TOML file")
    run.add_argument(
        "--out",
        type=Path,
        required=True,
        metavar="DIR",
        help="the directory to write the match into; it must be new or empty",
    )
    run.add_argument(
        "--no-preflight",
        action="store_true",
        help="start without first checking that each model endpoint answers",
    )
    verify = commands.add_parser(
        "verify",
        help="play a replay again and check it reproduces the match",
        description="Play a replay again and check that it reproduces the match.",
    )
    verify.add_argument("replay", type=Path, metavar="REPLAY", help="a replay.jsonl file")
    return parser


def _run(config_path: Path, out: Path, clocks: Clocks, *, preflight: bool) -> int:
    try:
        config = load_config(config_path)
    except ConfigError as e:
        raise _Failure(e) from None
    try:
        recorder = FileRecorder(out)
    except FileExistsError as e:
        # Without an errno it is FileRecorder's own: the directory is not empty. With one,
        # `out` exists and is not a directory.
        raise _Failure(e if e.errno is None else f"{out} is not a directory") from None
    except OSError as e:
        raise _Failure(f"cannot create {out}: {e.strerror}") from None
    llm_seats = [(n, seat) for n, seat in enumerate(config.seats) if seat.kind == "llm"]
    if preflight and llm_seats:
        # Said first, as the preflight waits on each endpoint, up to its timeout_s.
        checked = len(endpoints(llm_seats))
        _say(f"preflight: checking {checked} endpoint{'' if checked == 1 else 's'}")
    progress = _Progress(recorder, clocks)
    # A signal the process ignores, as `nohup` ignores SIGHUP, stays ignored.
    stopper = _Stopper()
    previous = {s: signal.getsignal(s) for s in STOP_SIGNALS}
    caught = [s for s, handler in previous.items() if handler is not signal.SIG_IGN]
    for s in caught:
        signal.signal(s, stopper)
    try:
        result = asyncio.run(_play(config, progress, clocks, stopper, preflight=preflight))
    except (ConfigError, PreflightError) as e:
        raise _Failure(e) from None
    except EndpointError as e:
        assert progress.snap is not None
        aborted = f"the match was aborted at {_clock(progress.snap['game_secs'])}: {e}"
        raise _Failure(_aborted(aborted, e, out)) from None
    except OSError as e:
        # The recorder's, as printing never raises (`_say`): the disk is full, or `out`
        # went away.
        where = f"cannot write {e.filename}" if e.filename else f"cannot write to {out}"
        message = "; ".join([f"{where}: {e.strerror or e}", *getattr(e, "__notes__", [])])
        if progress.snap is not None:
            message = f"the match was aborted at {_clock(progress.snap['game_secs'])}: {message}"
        raise _Failure(message) from None
    except KeyboardInterrupt as e:
        return _stopped(signal.SIGINT, progress, out, e)
    except asyncio.CancelledError as e:
        if stopper.received is None:
            raise
        return _stopped(stopper.received, progress, out, e)
    finally:
        for s in caught:
            signal.signal(s, previous[s])
    if stopper.received is not None:
        # It came as `asyncio.run` ended, once the match's task was done.
        return _stopped(stopper.received, progress, out, None)
    _summary(result, progress)
    _say(f"\nwrote {out}")
    return 0


async def _play(
    config: MatchConfig, recorder: Recorder, clocks: Clocks, stopper: _Stopper, *, preflight: bool
) -> dict[str, Any]:
    """`run_match`, its task handed to `stopper` first."""
    stopper.task, stopper.loop = asyncio.current_task(), asyncio.get_running_loop()
    if stopper.received is not None:
        raise asyncio.CancelledError
    return await run_match(config, recorder=recorder, preflight=preflight, clocks=clocks)


def _stopped(
    signum: signal.Signals, progress: "_Progress", out: Path, error: BaseException | None
) -> int:
    """Says that `signum` stopped the run, raising `error` if anything, and whether the
    match had ended, was aborted, or had not started; returns the exit code for it."""
    interrupted = "interrupted" if signum == signal.SIGINT else f"interrupted by {signum.name}"
    if progress.result is not None:
        _say(
            f"{interrupted} after the match ended: {_outcome(progress.result)}; {out} holds it",
            err=True,
        )
    elif progress.snap is None:
        _say(f"{interrupted} before the match started", err=True)
    else:
        aborted = f"{interrupted}: the match was aborted at {_clock(progress.snap['game_secs'])}"
        _say(_aborted(aborted, error, out), err=True)
    return 128 + signum


def _aborted(message: str, error: BaseException | None, out: Path) -> str:
    """`message`, saying the match was aborted, then the note that recording the abort
    failed too, if `error` has one, else that `out` holds the match so far. The note can
    be on what `error` was raised in the handling of: for Ctrl-C, `asyncio.run` cancels
    the match, then raises a `KeyboardInterrupt` of its own."""
    notes: list[str] = []
    while error is not None:
        notes += getattr(error, "__notes__", [])
        error = error.__context__
    return "; ".join([message, *notes]) if notes else f"{message}; {out} holds the match so far"


def _verify(replay: Path) -> int:
    try:
        report = verify_replay(replay)
    except OSError as e:
        raise _Failure(f"cannot read {replay}: {e.strerror}") from None
    reproduced = (
        f"{_count(report.ticks, 'tick')} ({_clock(report.ticks / TICKS_PER_SEC)}) reproduced,"
        f" {_count(report.snapshots_checked, 'snapshot')} checked"
    )
    if report.ok:
        lines = report.transcript_lines
        checked = (
            "no transcripts beside it to check"
            if lines is None
            else f"{_count(lines, 'transcript line')} checked"
        )
        _say("; ".join([f"{replay}: ok, {reproduced}, {checked}", *report.notes]))
        return 0
    found = f"{replay}: does not verify, {reproduced}: {report.mismatches[0]}"
    _say("; ".join([found, *report.notes]), err=True)
    return FAILED


class _Progress:
    """A `Recorder` that hands everything on to `recorder` and prints how the match
    goes: who plays it as it starts, then a row every game minute and at the end."""

    def __init__(self, recorder: Recorder, clocks: Clocks) -> None:
        self.recorder = recorder
        self.clocks = clocks
        # Whether a model plays any seat: if none does, the runner never waits.
        self.models = False
        self.decisions = 0
        self.timeouts = 0
        self.rate_limited = 0
        self.failed = 0
        self.invalid = 0
        self.capped = 0
        # The last snapshot, the tick of the last row printed, and the result once the
        # recorder has it.
        self.snap: dict[str, Any] | None = None
        self.result: dict[str, Any] | None = None
        self.printed: int | None = None
        # The wall and steady clocks as the match started.
        self.started = (0.0, 0.0)
        self.levels: dict[int, int] = {}

    def start(self, config: MatchConfig, catalog: Catalog, engine: Engine) -> None:
        self.recorder.start(config, catalog, engine)
        self.started = (self.clocks.wall(), self.clocks.steady())
        self.models = any(seat.kind != "bot" for seat in config.seats)
        sides = []
        for n, team in enumerate(TEAMS):
            labels = dict.fromkeys(seat.label for seat in config.seats[5 * n : 5 * n + 5])
            sides.append(f"{team.title()} {' + '.join(labels)}")
        _say(
            f"{' vs '.join(sides)}, seed {config.seed}, time cap {_clock(config.max_game_secs)}\n",
        )
        _say("       kills       structures")
        self._row(["time", "blue", "red", "blue", "red"], PROGRESS_COUNTS)

    def commands(self, entries: list[dict[str, Any]]) -> None:
        self.recorder.commands(entries)

    def events(self, entries: list[dict[str, Any]]) -> None:
        self.recorder.events(entries)

    def snapshot(self, snap: dict[str, Any]) -> None:
        self.recorder.snapshot(snap)
        self.snap = snap
        if snap["tick"] > 0 and snap["tick"] % MINUTE_TICKS == 0:
            self._progress()
        if not self.models:
            _stop_if_cancelled()

    def call(self, seat: int, record: CallRecord) -> None:
        self.recorder.call(seat, record)
        self.decisions += 1
        self.failed += len(record.failed)
        completion, decision = record.completion, record.decision
        if completion.timed_out:
            if completion.rate_limited:
                self.rate_limited += 1
            else:
                self.timeouts += 1
        elif completion.finish_reason == "length":
            self.capped += 1
        elif decision is not None and not decision.valid:
            self.invalid += 1

    def notice(self, text: str) -> None:
        self.recorder.notice(text)
        _say(text)

    def finish(self, result: dict[str, Any]) -> None:
        self.recorder.finish(result)
        self.result = result
        assert self.snap is not None
        if self.printed != self.snap["tick"]:
            self._progress()
        self.levels = {
            unit["seat"]: unit["level"] for unit in self.snap["units"] if unit["kind"] == "champion"
        }

    def abort(self, reason: str, result: dict[str, Any]) -> None:
        self.recorder.abort(reason, result)

    def _progress(self) -> None:
        snap = self.snap
        assert snap is not None
        blue, red = snap["teams"]
        self._row(
            [
                _clock(snap["game_secs"]),
                blue["kills"],
                red["kills"],
                blue["structures_destroyed"],
                red["structures_destroyed"],
            ],
            [self.decisions, self.timeouts, self.rate_limited, self.failed]
            + [self.invalid, self.capped],
        )
        self.printed = snap["tick"]

    def _row(self, cells: list[object], counts: list[Any]) -> None:
        """Prints a row: the game's `cells`, then, when a model plays, the model `counts`."""
        if self.models:
            cells = cells + counts
        widths = [5, 4, 4, 4, 4, *map(len, PROGRESS_COUNTS)][: len(cells)]
        _say("  ".join(f"{cell:>{w}}" for cell, w in zip(cells, widths, strict=True)))


def _say(*values: object, err: bool = False) -> None:
    """Prints `values` as `print` does, to stderr when `err`, and flushes them. A stream
    that cannot be written, as a pipe nothing reads any more or a closed terminal, is
    pointed at the null device for the rest of the run: the match goes on and is
    recorded as before, only no longer printed."""
    stream = sys.stderr if err else sys.stdout
    try:
        print(*values, file=stream, flush=True)
    except OSError:
        devnull = os.open(os.devnull, os.O_WRONLY)
        os.dup2(devnull, stream.fileno())
        os.close(devnull)


def _stop_if_cancelled() -> None:
    """Raises `CancelledError` once the running task has been asked to cancel.

    Ctrl-C and `STOP_SIGNALS` cancel the task, which only reaches it where it waits; a
    match no model plays never waits, so this brings it there."""
    task = asyncio.current_task()
    if task is not None and task.cancelling():
        raise asyncio.CancelledError


def _summary(result: dict[str, Any], progress: _Progress) -> None:
    """Prints the result, a row per seat, and, if a model plays any seat, a row of
    decisions, tokens, cost, and latency per such seat."""
    # The steady clock stops while the machine sleeps, so it gives the time awake.
    wall = progress.clocks.wall() - progress.started[0]
    awake = progress.clocks.steady() - progress.started[1]
    played = _wall(wall) if wall - awake <= SLEEP_GAP_S else f"{_wall(wall)}, {_wall(awake)} awake"
    _say(
        f"\nseed {result['seed']}: {_outcome(result)},"
        f" balance version {result['balance_version']}, played in {played}\n"
    )
    seats = result["seats"]
    _table(
        ["seat", "team", "role", "champion", "player", "K/D/A", "minions", "gold", "damage"]
        + ["level"],
        [
            [
                str(s["seat"]),
                s["team"].title(),
                s["role"].title(),
                s["champion"].title(),
                s["label"],
                f"{s['kills']}/{s['deaths']}/{s['assists']}",
                str(s["minion_kills"]),
                f"{s['gold_earned']:.0f}",
                f"{s['damage_to_champions']:.0f}",
                str(progress.levels[s["seat"]]),
            ]
            for s in seats
        ],
        right=5,
    )
    models = [s for s in seats if s["kind"] != "bot"]
    if not models:
        return
    _say()
    _table(
        ["seat", *PROGRESS_COUNTS, "rejected", "chat"]
        + ["tokens in", "tokens out", "cost", "latency", "p95"],
        [
            [
                str(s["seat"]),
                str(s["decisions"]),
                str(s["timeouts"]),
                str(s["rate_limited_timeouts"]),
                str(s["adapter_errors"]),
                str(s["invalid_decisions"]),
                str(s["cap_hits"]),
                str(s["model_commands_rejected"]),
                str(s["chat_messages"]),
                _maybe(s["prompt_tokens"], "{:,}".format),
                _maybe(s["completion_tokens"], "{:,}".format),
                _maybe(s["cost_usd"], _usd),
                _maybe(s["latency_s_mean"], "{:.1f} s".format),
                _maybe(s["latency_s_p95"], "{:.1f} s".format),
            ]
            for s in models
        ],
        right=1,
    )


def _outcome(result: dict[str, Any]) -> str:
    """How the match ended: `Red wins (core destroyed) at 33:09`."""
    reason = {"core_destroyed": "core destroyed", "time_cap": "time cap"}[result["end_reason"]]
    winner = "draw" if result["winner"] is None else f"{result['winner'].title()} wins"
    return f"{winner} ({reason}) at {_clock(result['duration_secs'])}"


def _table(headers: list[str], rows: list[list[str]], *, right: int) -> None:
    """Prints `rows` under `headers` in columns two spaces apart, the columns from index
    `right` on aligned right and those before it left."""
    widths = [max(len(cell) for cell in column) for column in zip(headers, *rows, strict=True)]
    for cells in [headers, *rows]:
        _say(
            "  ".join(
                f"{cell:>{w}}" if i >= right else f"{cell:<{w}}"
                for i, (cell, w) in enumerate(zip(cells, widths, strict=True))
            ).rstrip()
        )


def _count(n: int, thing: str) -> str:
    """`1 tick`, or `2 ticks`."""
    return f"{n} {thing}{'' if n == 1 else 's'}"


def _maybe(value: Any, shown: Callable[[Any], str]) -> str:
    return "-" if value is None else shown(value)


def _usd(cost: float) -> str:
    return "<$0.01" if 0 < cost < 0.005 else f"${cost:,.2f}"


def _clock(secs: float) -> str:
    """Game seconds as minutes and seconds, as `moba` prints them: `33:09`."""
    whole = int(secs)
    return f"{whole // 60}:{whole % 60:02d}"


def _wall(secs: float) -> str:
    """Wall-clock seconds as `4.2 s`, `3 min 5 s`, or `1 h 2 min`."""
    if secs < 60:
        return f"{secs:.1f} s"
    whole = int(secs)
    if whole < 3600:
        return f"{whole // 60} min {whole % 60} s"
    return f"{whole // 3600} h {whole % 3600 // 60} min"


if __name__ == "__main__":
    sys.exit(main())
