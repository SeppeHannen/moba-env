"""The adapters that play a match's seats: making them from its config, checking the
llm seats' endpoints before it starts, calling them all at once, making a call again
when the machine slept during it, and closing them."""

import asyncio
import json
import os
import time
from collections.abc import AsyncIterator, Awaitable, Callable
from contextlib import asynccontextmanager
from dataclasses import dataclass
from typing import Any, TypeVar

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
    "MAX_SLEEP_REDOS",
    "SLEEP_GAP_S",
    "Calls",
    "Clocks",
    "call_all",
    "closing",
    "endpoints",
    "make_players",
    "run_preflight",
]

# The preflight request: any answer will do.
PREFLIGHT_MESSAGES: Messages = [{"role": "user", "content": "Reply with OK."}]
PREFLIGHT_MAX_TOKENS = 16
# How far the wall clock may run ahead of the steady one over a call before the machine
# counts as having slept during it; NTP slews the wall clock by at most 0.5 ms a second.
SLEEP_GAP_S = 10.0
# How many times a call is made again for sleeps before its last attempt counts.
MAX_SLEEP_REDOS = 3

T = TypeVar("T")


@dataclass(frozen=True)
class Clocks:
    """What a call is timed on: `wall` runs on while the machine sleeps, and `steady`
    stops, as `time.monotonic` does on macOS and Linux."""

    wall: Callable[[], float] = time.time
    steady: Callable[[], float] = time.monotonic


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
        settings: list[Any] = [seat.base_url, seat.model, seat.api_key_env, seat.temperature]
        settings += [seat.max_tokens, seat.timeout_s, seat.retries, seat.extra]
        key = json.dumps(settings, sort_keys=True, default=repr)
        if key not in shared:
            shared[key] = _openai(n, seat)
            built.append(shared[key])
        players[n] = shared[key]
    return players


def _openai(n: int, seat: SeatConfig, *, max_tokens: int | None = None) -> OpenAICompatibleAdapter:
    """The adapter of llm seat `n`, or with `max_tokens` its preflight probe, which sends
    neither the seat's temperature nor its extra parameters."""
    if seat.base_url is None or seat.model is None:
        raise ConfigError(f"seat {n}: an llm seat needs base_url and model")
    probe = max_tokens is not None
    try:
        return OpenAICompatibleAdapter(
            base_url=seat.base_url,
            model=seat.model,
            api_key_env=seat.api_key_env,
            temperature=None if probe else seat.temperature,
            max_tokens=max_tokens if probe else seat.max_tokens,
            timeout_s=seat.timeout_s,
            retries=seat.retries,
            extra=None if probe else seat.extra,
        )
    except ConfigError as e:
        raise ConfigError(f"seat {n}: {e}") from None


def _seat_list(seats: list[int]) -> str:
    return f"seat {seats[0]}" if len(seats) == 1 else f"seats {', '.join(map(str, seats))}"


async def run_preflight(seats: list[tuple[int, SeatConfig]]) -> None:
    """Checks that each of the llm `seats` has its API key variable set and that each
    distinct base URL, model, and key variable answers one request."""
    unset: dict[str, list[int]] = {}
    for n, seat in seats:
        if seat.api_key_env is not None and not os.environ.get(seat.api_key_env):
            unset.setdefault(seat.api_key_env, []).append(n)
    if unset:
        raise PreflightError(
            "; ".join(
                f'{_seat_list(ns)}: api key env var "{var}" is not set' for var, ns in unset.items()
            )
        )
    groups = endpoints(seats)
    by_seat = dict(seats)
    probes: list[Adapter] = []
    async with closing(probes):
        for ns in groups.values():
            probes.append(_openai(ns[0], by_seat[ns[0]], max_tokens=PREFLIGHT_MAX_TOKENS))
        answers = await call_all([probe.complete(PREFLIGHT_MESSAGES) for probe in probes])
        failures = [
            f"{_seat_list(ns)} ({model} at {url}): {answer.error}"
            for ((url, model, _), ns), answer in zip(groups.items(), answers, strict=True)
            if answer.error is not None
        ]
        if failures:
            raise PreflightError("preflight failed: " + "; ".join(failures))


def endpoints(
    seats: list[tuple[int, SeatConfig]],
) -> dict[tuple[str | None, str | None, str | None], list[int]]:
    """The llm `seats` by the base URL, model, and key variable they share, each of which
    the preflight sends one request."""
    groups: dict[tuple[str | None, str | None, str | None], list[int]] = {}
    for n, seat in seats:
        groups.setdefault((seat.base_url, seat.model, seat.api_key_env), []).append(n)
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


class Calls:
    """Makes a match's model calls, a round's at once, timed on `clocks`.

    A call the machine slept during is made again once the round's other calls are in,
    up to `MAX_SLEEP_REDOS` times. The game waits for the round, so it decides on the
    same state. The attempt the machine slept during is dropped whatever it got, as the
    sleep can have cost it its connection, retries, or timeout, which its latency and
    counts would show; it is still returned, as its tokens were spent.

    Before an adapter is called after a sleep, whether during a call of its or since its
    last one ended, its connections are dropped: its pool times them on
    `time.monotonic`, which stops while the machine sleeps, so they look fresh after it,
    though a NAT or firewall may have dropped them meanwhile. No call of the adapter is
    running then, as each round's calls are all in before the next start."""

    def __init__(self, clocks: Clocks) -> None:
        self.clocks = clocks
        # When each adapter's last call ended, by the adapter's id.
        self._ended: dict[int, tuple[float, float]] = {}

    async def round(
        self, calls: list[tuple[Adapter, Messages]]
    ) -> list[tuple[Completion, list[Completion]]]:
        """Makes `calls`, each an adapter and its messages: for each, its last attempt's
        completion, and those dropped before it for a sleep, in order."""
        last: dict[int, Completion] = {}
        slept: list[list[Completion]] = [[] for _ in calls]
        pending = list(range(len(calls)))
        # The adapters with a call the machine slept during.
        stale: set[int] = set()
        while pending:
            now = self._now()
            for key, adapter in {id(calls[i][0]): calls[i][0] for i in pending}.items():
                ended = self._ended.get(key)
                if key in stale or (ended is not None and _asleep(ended, now)):
                    await adapter.drop_connections()
            timed = await call_all([self._timed(*calls[i]) for i in pending])
            stale, again = set(), []
            for i, (completion, start, end) in zip(pending, timed, strict=True):
                key = id(calls[i][0])
                if key not in self._ended or self._ended[key][1] < end[1]:
                    self._ended[key] = end
                if _asleep(start, end) and len(slept[i]) < MAX_SLEEP_REDOS:
                    slept[i].append(completion)
                    again.append(i)
                    stale.add(key)
                else:
                    last[i] = completion
            pending = again
        return [(last[i], slept[i]) for i in range(len(calls))]

    def _now(self) -> tuple[float, float]:
        return self.clocks.wall(), self.clocks.steady()

    async def _timed(
        self, adapter: Adapter, messages: Messages
    ) -> tuple[Completion, tuple[float, float], tuple[float, float]]:
        start = self._now()
        completion = await adapter.complete(messages)
        return completion, start, self._now()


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
