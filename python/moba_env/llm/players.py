"""The adapters that play a match's seats: making them from its config, checking the
llm seats' endpoints before it starts, calling them all at once, making a call again
when the machine slept during it or its provider failed it, and closing them."""

import asyncio
import json
import os
import time
from collections.abc import AsyncIterator, Awaitable, Callable
from contextlib import asynccontextmanager
from dataclasses import dataclass
from typing import Any, Literal, TypeVar

from moba_env.llm.adapter import (
    Adapter,
    Completion,
    Messages,
    OpenAICompatibleAdapter,
    StubAdapter,
)
from moba_env.llm.config import MatchConfig, SeatConfig
from moba_env.llm.errors import ConfigError, PreflightError

__all__ = [
    "MAX_OUTAGE_WAIT_S",
    "MAX_SLEEP_REDOS",
    "OUTAGE_BUDGET_S",
    "SLEEP_GAP_S",
    "Answer",
    "Attempts",
    "Calls",
    "Clocks",
    "RoundFailed",
    "call_all",
    "closing",
    "endpoint_name",
    "endpoints",
    "make_players",
    "one_line",
    "refused",
    "run_preflight",
    "seat_list",
]

# How far the wall clock may run ahead of the steady one over a call before the machine
# counts as having slept during it; NTP slews the wall clock by at most 0.5 ms a second.
SLEEP_GAP_S = 10.0
# How many times a call is made again for sleeps before its last attempt counts.
MAX_SLEEP_REDOS = 3
# How long, awake, a round keeps making again the calls its providers fail: most
# provider incidents clear within it, and a longer one aborts the match rather than
# leave it paused for hours.
OUTAGE_BUDGET_S = 15 * 60.0
# The longest wait between two tries of a round's failed calls; the waits double from 1 s.
MAX_OUTAGE_WAIT_S = 60.0
# The HTTP 4xx statuses that making a call again can mend: a request timeout and a rate
# limit. Every other 4xx refuses the request itself, but a 402 that says when to try
# again (`refused`).
RETRIED_4XX = (408, 429)

T = TypeVar("T")


@dataclass(frozen=True)
class Clocks:
    """What a call is timed on: `wall` runs on while the machine sleeps, and `steady`
    stops, as `time.monotonic` does on macOS and Linux. `sleep` waits on the steady
    clock, between tries of a round's failed calls."""

    wall: Callable[[], float] = time.time
    steady: Callable[[], float] = time.monotonic
    sleep: Callable[[float], Awaitable[None]] = asyncio.sleep


def make_players(
    config: MatchConfig, given: dict[int, Adapter], built: list[Adapter]
) -> dict[int, Adapter]:
    """The adapter of each seat a model plays: the one given, else one made from the
    seat's config and added to `built`."""
    players: dict[int, Adapter] = {}
    shared: dict[str, Adapter] = {}
    for n, seat in enumerate(config.seats):
        if seat.kind == "bot":
            continue
        if n in given:
            players[n] = given[n]
            continue
        if seat.kind == "stub":
            if seat.response is None:
                raise ConfigError(f"seat {n}: a stub seat needs a response")
            players[n] = StubAdapter(seat.response)
            built.append(players[n])
            continue
        key = _settings(seat)
        if key not in shared:
            shared[key] = _openai(n, seat)
            built.append(shared[key])
        players[n] = shared[key]
    return players


def _settings(seat: SeatConfig) -> str:
    """What an llm seat's adapter is made from: seats alike in all of it share one."""
    settings: list[Any] = [seat.base_url, seat.model, seat.api_key_env, seat.temperature]
    settings += [seat.max_tokens, seat.timeout_s, seat.retries, seat.extra]
    return json.dumps(settings, sort_keys=True, default=repr)


def _openai(n: int, seat: SeatConfig) -> OpenAICompatibleAdapter:
    """The adapter of llm seat `n`."""
    if seat.base_url is None or seat.model is None:
        raise ConfigError(f"seat {n}: an llm seat needs base_url and model")
    try:
        return OpenAICompatibleAdapter(
            base_url=seat.base_url,
            model=seat.model,
            api_key_env=seat.api_key_env,
            temperature=seat.temperature,
            max_tokens=seat.max_tokens,
            timeout_s=seat.timeout_s,
            retries=seat.retries,
            extra=seat.extra,
        )
    except ConfigError as e:
        raise ConfigError(f"seat {n}: {e}") from None


def seat_list(seats: list[int]) -> str:
    """`seat 3`, or `seats 0, 1, 2`."""
    return f"seat {seats[0]}" if len(seats) == 1 else f"seats {', '.join(map(str, seats))}"


def endpoint_name(seat: SeatConfig) -> str:
    """What plays `seat`, as a failure names it: `model at base_url` for an llm seat
    (never its key), else its label."""
    return f"{seat.model} at {seat.base_url}" if seat.kind == "llm" else seat.label


def one_line(text: str) -> str:
    """`text` with each run of whitespace one space, as a provider's error body may
    hold lines."""
    return " ".join(text.split())


async def run_preflight(
    seats: list[tuple[int, SeatConfig]], messages: Callable[[int], Messages]
) -> None:
    """Checks that each of the llm `seats` has its API key variable set, then sends each
    of `endpoints(seats)` the request its first seat makes in the match's first round:
    `messages(n)`, seat `n`'s messages then, with the seat's temperature, max_tokens,
    extra parameters, timeout, and retries. Each must answer with text, else
    `PreflightError` names the seats, the endpoint, and the error."""
    unset: dict[str, list[int]] = {}
    for n, seat in seats:
        if seat.api_key_env is not None and not os.environ.get(seat.api_key_env):
            unset.setdefault(seat.api_key_env, []).append(n)
    if unset:
        raise PreflightError(
            "; ".join(
                f'{seat_list(ns)}: api key env var "{var}" is not set' for var, ns in unset.items()
            )
        )
    groups = list(endpoints(seats).values())
    by_seat = dict(seats)
    probes: list[Adapter] = []
    async with closing(probes):
        for ns in groups:
            probes.append(_openai(ns[0], by_seat[ns[0]]))
        answers = await call_all(
            [probe.complete(messages(ns[0])) for probe, ns in zip(probes, groups, strict=True)]
        )
        failures = []
        for ns, answer in zip(groups, answers, strict=True):
            if answer.error is not None:
                why = answer.error
            elif not (answer.text or "").strip():
                why = "the reply has no text"
                if answer.finish_reason == "length":
                    why += "; it was cut at the output token cap"
            else:
                continue
            failures.append(f"{seat_list(ns)} ({endpoint_name(by_seat[ns[0]])}): {one_line(why)}")
        if failures:
            raise PreflightError("preflight failed: " + "; ".join(failures))


def endpoints(seats: list[tuple[int, SeatConfig]]) -> dict[str, list[int]]:
    """The llm `seats` by the settings they share (base URL, model, key variable,
    temperature, max_tokens, timeout_s, retries, and extra): the seats each adapter
    plays, each group of which the preflight sends one request."""
    groups: dict[str, list[int]] = {}
    for n, seat in seats:
        groups.setdefault(_settings(seat), []).append(n)
    return groups


@asynccontextmanager
async def closing(adapters: list[Adapter]) -> AsyncIterator[None]:
    """Closes each of `adapters` on leaving, even if one before it fails to. Leaving
    normally, the first such failure is raised; leaving on an exception, that exception
    goes on with a note of each."""
    try:
        yield
    except BaseException as e:
        for failure in await _close(adapters):
            e.add_note(f"closing an adapter failed too: {failure!r}")
        raise
    if failures := await _close(adapters):
        raise failures[0]


async def _close(adapters: list[Adapter]) -> list[Exception]:
    failures = []
    for adapter in adapters:
        try:
            await adapter.aclose()
        except Exception as e:  # noqa: BLE001 - any close failure, so the rest still close
            failures.append(e)
    return failures


def refused(completion: Completion) -> bool:
    """Whether the failed call `completion` was refused for its request itself, so that
    made again it would be refused again: an HTTP 3xx, a redirect, which says the base
    URL is wrong, or a 4xx but those in `RETRIED_4XX` and a 402 with a `Retry-After`
    header. That 402 is a limit on spending that clears, as OpenRouter's in-flight budget
    does once running requests settle; a 402 without it, as when credits run out, is not."""
    status = completion.status
    if status == 402 and completion.retry_after_header:
        return False
    return status is not None and 300 <= status < 500 and status not in RETRIED_4XX


@dataclass(frozen=True)
class Answer:
    """What a round got for one call: the attempt that counts, `completion` (a reply or
    a timeout), and the attempts dropped before it, in order: `slept`, each because the
    machine slept during it, and `failed`, each because its provider failed it."""

    completion: Completion
    slept: list[Completion]
    failed: list[Completion]


class Attempts:
    """The attempts of a round's `n` calls, each kept by its call's index as it ends, so
    that what the round spent is here however the round ends: in `counted`, the attempt
    that counts of each call that got a reply or timed out, and in `slept` and `failed`,
    the attempts dropped of each call (see `Answer`), a call's last attempt among its
    `failed` when its provider failed that too. A call cut off in flight, as by a
    cancellation, ended in no attempt, so nothing of it is here."""

    def __init__(self, n: int) -> None:
        self.counted: dict[int, Completion] = {}
        self.slept: list[list[Completion]] = [[] for _ in range(n)]
        self.failed: list[list[Completion]] = [[] for _ in range(n)]


class RoundFailed(Exception):
    """Calls of a round that no decision can come of: `failures`, each a call's index
    and its last attempt, refused (`refused`) when `outage` is false, else still failing
    for their provider once the round had spent `OUTAGE_BUDGET_S` on them. What the
    round's calls spent is in its `Attempts`."""

    def __init__(self, failures: list[tuple[int, Completion]], *, outage: bool) -> None:
        super().__init__(failures, outage)
        self.failures = failures
        self.outage = outage


class Calls:
    """Makes a match's model calls, a round's at once, timed on `clocks`. The game waits
    for the round, so a call made again decides on the same state.

    A call the machine slept during is made again once the round's other calls are in,
    up to `MAX_SLEEP_REDOS` times. The attempt the machine slept during is dropped
    whatever it got, as the sleep can have cost it its connection, retries, or timeout,
    which its latency and counts would show; it is still returned, as its tokens were
    spent.

    A call that fails without timing out, after its adapter's own retries, made no
    decision: its provider failed it. Refused for its request (`refused`), it raises
    `RoundFailed` once the round's other calls are in, as making it again cannot help.
    Otherwise (HTTP 408, 429, a 402 with a `Retry-After` header, a 5xx, a connection
    error, a reply that cannot be read, or an error the provider sent in place of a reply)
    it is made again with the round's other such calls, after a wait that doubles from
    1 s to `MAX_OUTAGE_WAIT_S`. Once the round has spent `OUTAGE_BUDGET_S` on the steady
    clock, so awake, any still failing raise `RoundFailed`.

    Before an adapter is called after a sleep, whether during a call of its or since its
    last one ended, its connections are dropped: its pool times them on
    `time.monotonic`, which stops while the machine sleeps, so they look fresh after it,
    though a NAT or firewall may have dropped them meanwhile. No call of the adapter is
    running then, as each try's calls are all in before the next starts."""

    def __init__(self, clocks: Clocks) -> None:
        self.clocks = clocks
        # When each adapter's last call ended, by the adapter's id.
        self._ended: dict[int, tuple[float, float]] = {}

    async def round(
        self,
        calls: list[tuple[Adapter, Messages]],
        attempts: Attempts,
        waiting: Callable[[list[tuple[int, Completion]]], None] | None = None,
    ) -> list[Answer]:
        """Makes `calls`, each an adapter and its messages: what each got. Each attempt
        is kept in `attempts`, `Attempts(len(calls))` at first, as it ends, so that what
        the round spent is there however it ends. The first time the round makes failed
        calls again, `waiting` is told which, each as its index and its attempt that
        failed."""
        started = self.clocks.steady()
        waited = False
        pending = list(range(len(calls)))
        # The adapters with a call the machine slept during.
        stale: set[int] = set()
        wait = 1.0
        while pending:
            now = self._now()
            for key, adapter in {id(calls[i][0]): calls[i][0] for i in pending}.items():
                ended = self._ended.get(key)
                if key in stale or (ended is not None and _asleep(ended, now)):
                    await adapter.drop_connections()
            kept = await call_all([self._attempt(i, *calls[i], attempts) for i in pending])
            outcomes = list(zip(pending, kept, strict=True))
            again = [i for i, kind in outcomes if kind == "slept"]
            stale = {id(calls[i][0]) for i in again}
            failing = [(i, attempts.failed[i][-1]) for i, kind in outcomes if kind == "failed"]
            refusals = [(i, c) for i, c in failing if refused(c)]
            if refusals or (failing and self.clocks.steady() - started >= OUTAGE_BUDGET_S):
                raise RoundFailed(refusals or failing, outage=not refusals)
            if failing:
                if waiting is not None and not waited:
                    waiting(failing)
                waited = True
                again += [i for i, _ in failing]
                await self.clocks.sleep(wait)
                wait = min(2 * wait, MAX_OUTAGE_WAIT_S)
            pending = sorted(again)
        return [
            Answer(attempts.counted[i], attempts.slept[i], attempts.failed[i])
            for i in range(len(calls))
        ]

    def _now(self) -> tuple[float, float]:
        return self.clocks.wall(), self.clocks.steady()

    async def _attempt(
        self, i: int, adapter: Adapter, messages: Messages, attempts: Attempts
    ) -> Literal["slept", "failed", "counted"]:
        """Makes an attempt of call `i` and keeps it in `attempts` as it ends: what it was
        kept as."""
        start = self._now()
        completion = await adapter.complete(messages)
        end = self._now()
        key = id(adapter)
        if key not in self._ended or self._ended[key][1] < end[1]:
            self._ended[key] = end
        if _asleep(start, end) and len(attempts.slept[i]) < MAX_SLEEP_REDOS:
            attempts.slept[i].append(completion)
            return "slept"
        if completion.error is not None and not completion.timed_out:
            attempts.failed[i].append(completion)
            return "failed"
        attempts.counted[i] = completion
        return "counted"


def _asleep(start: tuple[float, float], end: tuple[float, float]) -> bool:
    """Whether the machine slept between `start` and `end`, each read as (wall, steady)."""
    return (end[0] - start[0]) - (end[1] - start[1]) > SLEEP_GAP_S


async def call_all(calls: list[Awaitable[T]]) -> list[T]:
    """Runs `calls` at once. When one raises, or this is cancelled, the others are
    cancelled and waited for before the exception goes on."""
    tasks = [asyncio.ensure_future(call) for call in calls]
    try:
        return await asyncio.gather(*tasks)
    except BaseException:
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        raise
