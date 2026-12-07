"""The match runner: plays a match from its config, every model seat deciding each round.

Rounds start at tick 0 and come every `decision_interval` game seconds until the game
ends. In a round each seat a model plays observes, gets its user message, and all the
model calls run at once; then, in seat order, each seat's decision is issued, and the
engine plays on to the next round. The recorder gets the commands and events as they
come and a snapshot at each multiple of 10 ticks and at the game's end. Nothing here
depends on which model plays a seat, and the order the calls finish in changes nothing.
"""

import asyncio
import json
import math
import os
import statistics
from collections import deque
from collections.abc import AsyncIterator, Awaitable, Mapping
from contextlib import asynccontextmanager
from dataclasses import dataclass, field
from typing import Any, Protocol

from moba_env._core import Engine
from moba_env.catalog import Catalog
from moba_env.llm.actions import MAX_CHAT_CHARS, Decision, parse_decision
from moba_env.llm.adapter import (
    Adapter,
    Completion,
    Messages,
    OpenAICompatibleAdapter,
    StubAdapter,
)
from moba_env.llm.config import MatchConfig, SeatConfig, decision_ticks
from moba_env.llm.errors import ConfigError, PreflightError
from moba_env.llm.prompt import HistoryEntry, TurnInput, system_prompt, user_message
from moba_env.llm.render import num

__all__ = ["CallRecord", "NullRecorder", "Recorder", "run_match"]

# The ticks between two snapshots; the engine stops at each multiple of them, and at
# each round, to hand what it played to the recorder.
STEP_TICKS = 10
# The command source of what the runner issues for a model, and of the skill points it
# spends for one.
SOURCE = "agent"
AUTO_LEVEL_SOURCE = "auto_level"
# The preflight request: any answer will do.
PREFLIGHT_MESSAGES: Messages = [{"role": "user", "content": "Reply with OK."}]
PREFLIGHT_MAX_TOKENS = 16


@dataclass(frozen=True)
class CallRecord:
    """One model call: the round's tick and game time, the prompts sent, the completion,
    what was read of it (`None` when the call timed out or failed), and each command
    issued from it, as `{"command", "result"}` with `None` or the reason it was refused.
    The skill points spent for the seat afterwards are in the command log only."""

    tick: int
    game_secs: float
    system_prompt: str
    user_message: str
    completion: Completion
    decision: Decision | None
    issued: list[dict[str, Any]]


class Recorder(Protocol):
    """Where a match goes as it is played.

    Once the engine exists the runner calls `start`, then `snapshot` for tick 0. Each
    round it calls `call` for every model call, in seat order. Play then stops at each
    multiple of 10 ticks up to the next round, and at the round: after each stop come
    `commands` with the command log drained and `events` with the new events (each only
    when there are some), then `snapshot` at a multiple of 10 ticks or the game's end.
    Last comes `finish` with the result, or, when anything raises after `start`
    (`finish` included), `abort` with why and the result so far (its `end_reason`
    `"aborted"`), before the exception goes on.
    """

    def start(self, config: MatchConfig, catalog: Catalog, engine: Engine) -> None: ...

    def commands(self, entries: list[dict[str, Any]]) -> None: ...

    def events(self, entries: list[dict[str, Any]]) -> None: ...

    def snapshot(self, snap: dict[str, Any]) -> None: ...

    def call(self, seat: int, record: CallRecord) -> None: ...

    def finish(self, result: dict[str, Any]) -> None: ...

    def abort(self, reason: str, result: dict[str, Any]) -> None: ...


class NullRecorder:
    """A recorder that keeps nothing."""

    def start(self, config: MatchConfig, catalog: Catalog, engine: Engine) -> None:
        pass

    def commands(self, entries: list[dict[str, Any]]) -> None:
        pass

    def events(self, entries: list[dict[str, Any]]) -> None:
        pass

    def snapshot(self, snap: dict[str, Any]) -> None:
        pass

    def call(self, seat: int, record: CallRecord) -> None:
        pass

    def finish(self, result: dict[str, Any]) -> None:
        pass

    def abort(self, reason: str, result: dict[str, Any]) -> None:
        pass


async def run_match(
    config: MatchConfig,
    *,
    recorder: Recorder | None = None,
    adapters: Mapping[int, Adapter] | None = None,
    preflight: bool = True,
) -> dict[str, Any]:
    """Plays the match `config` describes and returns its result.

    `bot` seats are played by the engine's bots and never called. Every other seat is
    played by its adapter in `adapters`, else by one made from its config: a
    `StubAdapter(response)` for a stub, an `OpenAICompatibleAdapter` for an llm seat
    (seats with the same settings share one). The adapters made here are all closed when
    the match ends, however it ends and even if one fails to close: after a match that
    ended well the first such failure is raised, and on the exception of one that did
    not it is added as a note. Adapters passed in are the caller's.

    Before the engine exists, a config that cannot be played raises `ConfigError`, and
    with `preflight` every llm seat without a passed-in adapter must have its API key
    variable set and its endpoint answer one request, else `PreflightError` names the
    seats and the problem.

    Each decision is issued in seat order: its standing order (none keeps the current
    one), its actions in order, then, with `auto_level`, the skill points left are spent
    by the champion's level order. An invalid reply, a timeout, or a failed call issues
    nothing from the model. The seat's next user message shows its notes (the last it
    wrote), its last `history_decisions` decisions with what came of each, and, when its
    team has chat on, the chat its teammates sent with their previous decisions. Only
    the teammates a model plays read chat: a seat with none has chat off.

    The result: `winner`, `end_reason` (`"core_destroyed"`, `"time_cap"`, or
    `"aborted"`), `duration_secs` (game time), `seed`, `balance_version`, `map_version`,
    `config` (the TOML text), `teams` (each team's final `team_stats`), and `seats`, each
    with its seat, team, role, champion, label, and kind, its `seat_stats`, and
    `decisions`, `invalid_decisions`, `invalid_decision_rate` (of the replies received,
    which are the decisions less the timeouts and failed calls; `None` without one),
    `timeouts`, `adapter_errors`, `rejects` (of the model's own commands),
    `chat_messages` (sent to teammates), the summed `prompt_tokens`,
    `completion_tokens`, and `reasoning_tokens` (`None` when no call reported them),
    `cost_usd` (from the prompt and completion tokens; `None` without prices), and
    `latency_s_mean` and `latency_s_p95` (`None` without calls).
    """
    recorder = NullRecorder() if recorder is None else recorder
    given = dict(adapters or {})
    interval = decision_ticks(config.decision_interval)
    if len(config.seats) != 10:
        raise ConfigError(f"seats: a match needs 10, got {len(config.seats)}")
    for seat in given:
        if not 0 <= seat < 10 or config.seats[seat].kind == "bot":
            raise ConfigError(f"adapters: seat {seat} is not one a model plays")
    if preflight:
        await _preflight(
            [(n, s) for n, s in enumerate(config.seats) if s.kind == "llm" and n not in given]
        )
    built: list[Adapter] = []
    async with _closing(built):
        players = _players(config, given, built)
        return await _Match(config, players, recorder, interval).play()


@asynccontextmanager
async def _closing(adapters: list[Adapter]) -> AsyncIterator[None]:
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


@dataclass
class _Counts:
    """What a seat's model did over the match."""

    decisions: int = 0
    invalid_decisions: int = 0
    timeouts: int = 0
    adapter_errors: int = 0
    rejects: int = 0
    chat_messages: int = 0
    prompt_tokens: int | None = None
    completion_tokens: int | None = None
    reasoning_tokens: int | None = None
    latencies: list[float] = field(default_factory=list)

    def add(self, completion: Completion) -> None:
        self.decisions += 1
        self.latencies.append(completion.latency_s)
        self.prompt_tokens = _plus(self.prompt_tokens, completion.prompt_tokens)
        self.completion_tokens = _plus(self.completion_tokens, completion.completion_tokens)
        self.reasoning_tokens = _plus(self.reasoning_tokens, completion.reasoning_tokens)

    def result(self, config: SeatConfig) -> dict[str, Any]:
        cost = None
        prompt_price, completion_price = config.input_price_per_mtok, config.output_price_per_mtok
        tokens = (self.prompt_tokens, self.completion_tokens)
        if prompt_price is not None and completion_price is not None and tokens != (None, None):
            prompt, completion = (t or 0 for t in tokens)
            cost = (prompt * prompt_price + completion * completion_price) / 1e6
        latencies = sorted(self.latencies)
        replies = self.decisions - self.timeouts - self.adapter_errors
        return {
            "decisions": self.decisions,
            "invalid_decisions": self.invalid_decisions,
            "invalid_decision_rate": self.invalid_decisions / replies if replies else None,
            "timeouts": self.timeouts,
            "adapter_errors": self.adapter_errors,
            "rejects": self.rejects,
            "chat_messages": self.chat_messages,
            "prompt_tokens": self.prompt_tokens,
            "completion_tokens": self.completion_tokens,
            "reasoning_tokens": self.reasoning_tokens,
            "cost_usd": cost,
            "latency_s_mean": statistics.fmean(latencies) if latencies else None,
            # The nearest-rank 95th percentile.
            "latency_s_p95": (
                float(latencies[math.ceil(0.95 * len(latencies)) - 1]) if latencies else None
            ),
        }


def _plus(total: int | None, n: int | None) -> int | None:
    return total if n is None else (total or 0) + n


@dataclass
class _Seat:
    """A seat a model plays: its adapter and system prompt, the teammates who read its
    chat (those a model plays, when the team has chat on), what it carries from one
    round to the next, and its counts."""

    seat: int
    team: str
    adapter: Adapter
    system: str
    chat_readers: int
    level_order: list[str]
    history: deque[HistoryEntry]
    notes: str | None = None
    inbox: list[tuple[int, str]] = field(default_factory=list)
    counts: _Counts = field(default_factory=_Counts)


class _Match:
    def __init__(
        self,
        config: MatchConfig,
        players: dict[int, Adapter],
        recorder: Recorder,
        interval: int,
    ) -> None:
        self.config = config
        self.recorder = recorder
        self.interval = interval
        self.engine = Engine(
            config.seed,
            max_game_secs=config.max_game_secs,
            bot_seats=[n for n, s in enumerate(config.seats) if s.kind == "bot"],
            bot_decide_every_ticks=config.bot_decide_every_ticks,
        )
        self.catalog = Catalog(self.engine.catalog())
        self.seats: dict[int, _Seat] = {}
        teams = {n: self.catalog.seat(n)["team"] for n in players}
        for n in sorted(players):
            info = self.catalog.seat(n)
            mates = sum(teams[m] == info["team"] for m in players) - 1
            readers = mates if config.chat[info["team"]] else 0
            self.seats[n] = _Seat(
                seat=n,
                team=info["team"],
                adapter=players[n],
                system=system_prompt(
                    n,
                    self.catalog,
                    decision_interval=config.decision_interval,
                    chat_readers=readers,
                ),
                chat_readers=readers,
                level_order=self.catalog.champion(info["champion"])["level_order"],
                history=deque(maxlen=config.history_decisions),
            )
        self.events_read = 0
        # The tick of the previous round: announcements and pings from then on are new.
        self.since = 0

    async def play(self) -> dict[str, Any]:
        engine, recorder = self.engine, self.recorder
        try:
            recorder.start(self.config, self.catalog, engine)
            recorder.snapshot(engine.snapshot())
            while engine.outcome is None:
                await self._round()
                self._play_to(engine.tick + self.interval)
            result = self._result(aborted=False)
            recorder.finish(result)
        except BaseException as e:
            reason = f"{type(e).__name__}: {e}" if str(e) else type(e).__name__
            recorder.abort(reason, self._result(aborted=True))
            raise
        return result

    async def _round(self) -> None:
        engine = self.engine
        tick, secs = engine.tick, engine.game_secs
        turns = []
        for seat in self.seats.values():
            obs = engine.observe(seat.seat, self.since)
            turn = TurnInput(obs=obs, notes=seat.notes, history=list(seat.history), chat=seat.inbox)
            turns.append((seat, obs, user_message(turn, self.catalog)))
            seat.inbox = []
        self.since = tick
        completions = await _all(
            [
                seat.adapter.complete(
                    [{"role": "system", "content": seat.system}, {"role": "user", "content": user}]
                )
                for seat, _, user in turns
            ]
        )
        for (seat, obs, user), completion in zip(turns, completions, strict=True):
            decision, issued, shown, results = self._decide(seat, completion)
            if self.config.auto_level:
                self._auto_level(seat, obs["me"], issued)
            seat.history.append(HistoryEntry(game_secs=secs, decision=shown, results=results))
            record = CallRecord(tick, secs, seat.system, user, completion, decision, issued)
            self.recorder.call(seat.seat, record)

    def _decide(
        self, seat: _Seat, completion: Completion
    ) -> tuple[Decision | None, list[dict[str, Any]], str, list[str]]:
        """Reads `completion` and issues what it decided: what was read, what was issued,
        and the decision and its results as the seat's history shows them."""
        counts = seat.counts
        counts.add(completion)
        if completion.timed_out:
            counts.timeouts += 1
            return None, [], "no reply: the call timed out", []
        if completion.error is not None:
            counts.adapter_errors += 1
            return None, [], "no reply: the call failed", []
        decision = parse_decision(completion.text, seat.seat, self.catalog)
        if not decision.valid:
            counts.invalid_decisions += 1
            return decision, [], f"invalid: {decision.failure}", []
        issued = []
        results = []
        order = [] if decision.standing_order is None else [decision.standing_order]
        for command in order + decision.actions:
            reason = self.engine.issue(seat.seat, command, source=SOURCE)
            issued.append({"command": command, "result": reason})
            if reason is None:
                results.append(f"{_brief(command)}: accepted")
            else:
                counts.rejects += 1
                results.append(f"{_brief(command)}: rejected, {reason}")
        results += decision.errors
        if decision.notes is not None:
            seat.notes = decision.notes
        if decision.chat and seat.chat_readers:
            counts.chat_messages += 1
            for mate in self.seats.values():
                if mate.team == seat.team and mate is not seat:
                    mate.inbox.append((seat.seat, decision.chat))
            if decision.chat_truncated:
                results.append(f"chat: cut to {MAX_CHAT_CHARS} characters")
        return decision, issued, _shown(decision), results

    def _auto_level(self, seat: _Seat, me: dict[str, Any], issued: list[dict[str, Any]]) -> None:
        """Spends the skill points `seat` left unspent, each on the first slot to try
        (`_to_try`) whose level_up is accepted, as the bots spend theirs."""
        ranks = dict(zip("QWER", me["ranks"], strict=True))
        points = me["skill_points"]
        for entry in issued:
            command = entry["command"]
            if command["type"] == "level_up" and entry["result"] is None:
                ranks[command["ability"]] += 1
                points -= 1
        while points > 0:
            for slot in _to_try(seat.level_order, ranks):
                command = {"type": "level_up", "ability": slot}
                if self.engine.issue(seat.seat, command, source=AUTO_LEVEL_SOURCE) is None:
                    ranks[slot] += 1
                    points -= 1
                    break
            else:
                return

    def _play_to(self, target: int) -> None:
        """Plays on to tick `target` or the game's end in steps that stop at each multiple
        of `STEP_TICKS`, snapshotting at those and at the end."""
        engine, recorder = self.engine, self.recorder
        while engine.outcome is None and engine.tick < target:
            engine.advance(min(target, (engine.tick // STEP_TICKS + 1) * STEP_TICKS) - engine.tick)
            if commands := engine.drain_command_log():
                recorder.commands(commands)
            if events := engine.events(self.events_read):
                self.events_read += len(events)
                recorder.events(events)
            if engine.tick % STEP_TICKS == 0 or engine.outcome is not None:
                recorder.snapshot(engine.snapshot())

    def _result(self, *, aborted: bool) -> dict[str, Any]:
        """The result as the game stands, its outcome left out when `aborted`."""
        engine, config = self.engine, self.config
        outcome = None if aborted else engine.outcome
        blue, red = engine.team_stats()
        seats = []
        for info, stats, seat_config in zip(
            self.catalog.raw["seats"], engine.seat_stats(), config.seats, strict=True
        ):
            seat = self.seats.get(info["seat"])
            counts = _Counts() if seat is None else seat.counts
            seats.append(
                {
                    "seat": info["seat"],
                    "team": info["team"],
                    "role": info["role"],
                    "champion": info["champion"],
                    "label": seat_config.label,
                    "kind": seat_config.kind,
                    **stats,
                    **counts.result(seat_config),
                }
            )
        return {
            "winner": None if outcome is None else outcome["winner"],
            "end_reason": "aborted" if outcome is None else outcome["reason"],
            "duration_secs": engine.game_secs,
            "seed": config.seed,
            "balance_version": self.catalog.raw["balance_version"],
            "map_version": self.catalog.raw["map_version"],
            "config": config.source_text,
            "teams": {"blue": blue, "red": red},
            "seats": seats,
        }


async def _all(calls: list[Awaitable[Completion]]) -> list[Completion]:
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


def _to_try(order: list[str], ranks: dict[str, int]) -> list[str]:
    """The slots to try for the next skill point: each with an entry in the champion's
    level `order` beyond its rank, in the order of the first such entries, then the
    other slots."""
    seen = dict.fromkeys(ranks, 0)
    slots: list[str] = []
    for slot in order:
        seen[slot] += 1
        if seen[slot] > ranks[slot] and slot not in slots:
            slots.append(slot)
    return slots + [slot for slot in ranks if slot not in slots]


def _brief(command: dict[str, Any]) -> str:
    """A command as its result names it: its type, then its values, as in `buy boots`,
    `cast W 7`, or `move_to 6000 6000`."""
    words = [command["type"]]
    for key, value in command.items():
        if key != "type":
            words += [_word(v) for v in value] if isinstance(value, list) else [_word(value)]
    return " ".join(words)


def _word(value: Any) -> str:
    return num(value) if isinstance(value, float) else str(value)


def _shown(decision: Decision) -> str:
    """A valid decision as its history entry shows it: its standing order, actions, and
    chat as compact JSON, whole numbers without a decimal point. Its notes show on
    their own line."""
    shown: dict[str, Any] = {}
    if decision.standing_order is not None:
        shown["standing_order"] = decision.standing_order
    if decision.actions:
        shown["actions"] = decision.actions
    if decision.chat:
        shown["chat"] = decision.chat
    return json.dumps(_whole(shown), ensure_ascii=False)


def _whole(value: Any) -> Any:
    """`value` with every whole float in it an int: points read `[6000, 6000]`."""
    if isinstance(value, float) and value.is_integer():
        return int(value)
    if isinstance(value, list):
        return [_whole(v) for v in value]
    if isinstance(value, dict):
        return {k: _whole(v) for k, v in value.items()}
    return value


def _players(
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


async def _preflight(seats: list[tuple[int, SeatConfig]]) -> None:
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
    groups: dict[tuple[str | None, str | None, str | None], list[int]] = {}
    for n, seat in seats:
        groups.setdefault((seat.base_url, seat.model, seat.api_key_env), []).append(n)
    by_seat = dict(seats)
    probes: list[Adapter] = []
    async with _closing(probes):
        for ns in groups.values():
            probes.append(_openai(ns[0], by_seat[ns[0]], max_tokens=PREFLIGHT_MAX_TOKENS))
        answers = await _all([probe.complete(PREFLIGHT_MESSAGES) for probe in probes])
        failures = [
            f"{_seat_list(ns)} ({model} at {url}): {answer.error}"
            for ((url, model, _), ns), answer in zip(groups.items(), answers, strict=True)
            if answer.error is not None
        ]
        if failures:
            raise PreflightError("preflight failed: " + "; ".join(failures))
