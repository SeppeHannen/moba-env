"""The match runner: plays a match from its config, every model seat deciding each round.

Rounds start at tick 0 and come every `decision_interval` game seconds until the game
ends. In a round each seat a model plays observes, gets its user message, and all the
model calls run at once; then, in seat order, each seat's decision is issued, and the
engine plays on to the next round. The recorder gets the commands and events as they
come and a snapshot at each multiple of 10 ticks and at the game's end. Nothing here
depends on which model plays a seat, and the order the calls finish in changes nothing.
A call the machine slept during is made again (`players.Calls`), so a match survives
the machine sleeping, and so is one its provider failed, so an outage pauses the match
rather than playing it with idle seats; a call refused for its request, or an outage
past the budget, aborts the match (`EndpointError`).
"""

import json
import math
import statistics
from collections import deque
from collections.abc import Mapping
from dataclasses import dataclass, field
from typing import Any, Protocol

from moba_env import HARNESS_VERSION
from moba_env._core import TICKS_PER_SEC, Engine
from moba_env.catalog import Catalog
from moba_env.llm.actions import MAX_CHAT_CHARS, MAX_NOTES_CHARS, Decision, parse_decision
from moba_env.llm.adapter import Adapter, Completion, Messages
from moba_env.llm.config import MatchConfig, SeatConfig, decision_ticks
from moba_env.llm.errors import ConfigError, EndpointError
from moba_env.llm.players import (
    OUTAGE_BUDGET_S,
    Attempts,
    Calls,
    Clocks,
    RoundFailed,
    closing,
    endpoint_name,
    make_players,
    one_line,
    run_preflight,
    seat_list,
)
from moba_env.llm.prompt import HistoryEntry, TurnInput, system_prompt, user_message
from moba_env.llm.render import clock, num

__all__ = ["CallRecord", "NullRecorder", "Recorder", "auto_level", "run_match"]

# The ticks between two snapshots; the engine stops at each multiple of them, and at
# each round, to hand what it played to the recorder.
STEP_TICKS = 10
# The command source of what the runner issues for a model, and of the skill points it
# spends for one.
SOURCE = "agent"
AUTO_LEVEL_SOURCE = "auto_level"
# What a seat's history says of a reply its provider cut at the output token cap.
CAP_HIT = "your reply hit the output token cap"
# The most chat messages a seat's message carries: five rounds of four teammates
# chatting, so a seat whose calls keep timing out is not sent ever longer messages.
MAX_CARRIED_CHAT = 20
# The most rounds back a seat's message carries announcements and pings from, for the
# same reason.
MAX_CARRIED_ROUNDS = 5


@dataclass(frozen=True)
class CallRecord:
    """One model call: the round's tick and game time, the prompts sent, the completion,
    what was read of it (`None` when the call timed out), each command issued from it,
    as `{"command", "result"}` with `None` or the reason it was refused, and the
    attempts dropped before the completion's, whose tokens count in the seat's too:
    `slept`, because the machine slept during each, and `failed`, because its provider
    failed each. The skill points spent for the seat afterwards are in the command log
    only. A call of the round a match was aborted in issued nothing."""

    tick: int
    game_secs: float
    system_prompt: str
    user_message: str
    completion: Completion
    decision: Decision | None
    issued: list[dict[str, Any]]
    slept: list[Completion]
    failed: list[Completion]


class Recorder(Protocol):
    """Where a match goes as it is played.

    Once the engine exists the runner calls `start`, then `snapshot` for tick 0. Each
    round it calls `call` for every model call, in seat order; in a round that ends
    otherwise, as when its calls abort the match, one raises, or the match is cancelled,
    for each that got a reply or timed out before then. Play then stops at each multiple
    of 10 ticks up to the next round, and at the round: after each stop come
    `commands` with the command log drained and `events` with the new events (each only
    when there are some), then `snapshot` at a multiple of 10 ticks or the game's end.
    Last comes `finish` with the result, or, when anything raises after `start`
    (`finish` included), `abort` with why and the result so far (its `end_reason`
    `"aborted"`), before the exception goes on; should `abort` raise too, the exception
    that goes on is still the first, with a note saying so. In a round, `notice` gets a
    line for the console that no file holds: that the round waits on a provider that
    failed calls of it, and that they answered again.
    """

    def start(self, config: MatchConfig, catalog: Catalog, engine: Engine) -> None: ...

    def commands(self, entries: list[dict[str, Any]]) -> None: ...

    def events(self, entries: list[dict[str, Any]]) -> None: ...

    def snapshot(self, snap: dict[str, Any]) -> None: ...

    def call(self, seat: int, record: CallRecord) -> None: ...

    def notice(self, text: str) -> None: ...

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

    def notice(self, text: str) -> None:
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
    clocks: Clocks | None = None,
) -> dict[str, Any]:
    """Plays the match `config` describes and returns its result.

    `bot` seats are played by the engine's bots and never called. Every other seat is
    played by its adapter in `adapters`, else by one made from its config: a
    `StubAdapter(response)` for a stub, an `OpenAICompatibleAdapter` for an llm seat
    (seats with the same settings share one). The adapters made here are all closed when
    the match ends, however it ends and even if one fails to close: after a match that
    ended well the first such failure is raised, and on the exception of one that did
    not it is added as a note. Adapters passed in are the caller's.

    Before the match starts, a config that cannot be played raises `ConfigError`, and
    with `preflight` every llm seat without a passed-in adapter must have its API key
    variable set and its endpoint answer, with text, the request its first seat makes
    in the first round (`players.run_preflight`), else `PreflightError` names the seats
    and the problem.

    A call during which the machine slept, by `clocks` (`time.time`, `time.monotonic`,
    and `asyncio.sleep` when `None`), is made again, on new connections, and so is a
    call its provider failed, after a wait, for up to `OUTAGE_BUDGET_S` of the round
    (`Calls`); the game waits meanwhile. A call refused for its request (an HTTP 3xx, or
    a 4xx but 408, 429, and a 402 with a `Retry-After` header), or calls still failing
    once the budget is spent, abort the match with `EndpointError`, which names the
    seats, the endpoint, and the error. The seat's tokens and cost count every attempt,
    as each was spent, but one cut off in flight, as by a cancellation, which brought
    back nothing to count; the rest counts the last.

    Each decision is issued in seat order: its standing order (none keeps the current
    one), its actions in order, then, with `auto_level`, the skill points left are spent
    by the champion's level order. An invalid reply or a timeout issues nothing from the
    model. The seat's next user message shows its notes (the last it wrote), its last
    `history_decisions` decisions with what came of each, and, when its team has chat
    on, the chat its teammates sent with their previous decisions. Only the teammates a
    model plays read chat: a seat with none has chat off. A seat whose call timed out
    never read its message, so its next one shows that chat again, and the
    announcements and pings since the last round it replied in.

    The result: `winner`, `end_reason` (`"core_destroyed"`, `"time_cap"`, or
    `"aborted"`), `abort_reason` (why it was aborted, else `None`), `duration_secs`
    (game time), `seed`, `rules_version`, `balance_version`, `map_version`,
    `harness_version` (`moba_env.HARNESS_VERSION`), `config` (the TOML text), `teams`
    (each team's final `team_stats`), and `seats`, each with its seat, team, role,
    champion, label, and kind, its `seat_stats`, and `decisions`, `invalid_decisions`
    (but for those cut at the output token cap, which are `cap_hits`, read or not),
    `invalid_decision_rate` (of the replies received not cut at the cap; `None` without
    one), `cap_hits`, `finish_reasons` (how many replies ended for each reason their
    provider gave), `timeouts`, `rate_limited_timeouts` (apart from the others, the
    timeouts of calls that got an HTTP 429, or a 402 with a `Retry-After` header, on any
    HTTP attempt of the attempt that counts, its `attempts`), `adapter_errors` (the
    attempts their provider failed, each made again but the last of a call still failing
    when its round aborted the match),
    `model_commands_rejected` (of the model's own commands, those refused;
    `commands_rejected` counts every source's), `chat_messages` (sent to teammates), the
    summed `prompt_tokens`, `cached_tokens`, `completion_tokens`, and `reasoning_tokens`
    of every attempt (`None` when no call reported them), `cost_usd` (from the prompt,
    cached, and completion tokens, the cached ones at the input price without
    `cached_input_price_per_mtok`; `None` without prices), and `latency_s_mean` and
    `latency_s_p95` (of the replies; `None` without).
    """
    recorder = NullRecorder() if recorder is None else recorder
    given = dict(adapters or {})
    interval = decision_ticks(config.decision_interval)
    if len(config.seats) != 10:
        raise ConfigError(f"seats: a match needs 10, got {len(config.seats)}")
    for seat in given:
        if not 0 <= seat < 10 or config.seats[seat].kind == "bot":
            raise ConfigError(f"adapters: seat {seat} is not one a model plays")
    match = _Match(config, recorder, interval, Clocks() if clocks is None else clocks)
    if preflight:
        await run_preflight(
            [(n, s) for n, s in enumerate(config.seats) if s.kind == "llm" and n not in given],
            match.messages,
        )
    built: list[Adapter] = []
    async with closing(built):
        players = make_players(config, given, built)
        return await match.play(players)


@dataclass
class _Counts:
    """What a seat's model did over the match."""

    decisions: int = 0
    invalid_decisions: int = 0
    cap_hits: int = 0
    finish_reasons: dict[str, int] = field(default_factory=dict)
    timeouts: int = 0
    rate_limited_timeouts: int = 0
    adapter_errors: int = 0
    model_commands_rejected: int = 0
    chat_messages: int = 0
    prompt_tokens: int | None = None
    cached_tokens: int | None = None
    completion_tokens: int | None = None
    reasoning_tokens: int | None = None
    # Of the replies: a timeout's latency is its deadline.
    latencies: list[float] = field(default_factory=list)

    def decided(self, completion: Completion) -> None:
        """Counts a decision by `completion`, the attempt that counts of its call; what
        the call's attempts spent counts apart (`spend`)."""
        self.decisions += 1
        if not completion.timed_out:
            self.latencies.append(completion.latency_s)
            if (reason := completion.finish_reason) is not None:
                self.finish_reasons[reason] = self.finish_reasons.get(reason, 0) + 1

    def spend(self, attempts: list[Completion], failed: list[Completion]) -> None:
        """Counts the tokens of `attempts` and of `failed`, the attempts its provider
        failed, and these as `adapter_errors`."""
        self.adapter_errors += len(failed)
        for attempt in [*attempts, *failed]:
            self.prompt_tokens = _plus(self.prompt_tokens, attempt.prompt_tokens)
            self.cached_tokens = _plus(self.cached_tokens, attempt.cached_tokens)
            self.completion_tokens = _plus(self.completion_tokens, attempt.completion_tokens)
            self.reasoning_tokens = _plus(self.reasoning_tokens, attempt.reasoning_tokens)

    def result(self, config: SeatConfig) -> dict[str, Any]:
        cost = None
        prompt_price, completion_price = config.input_price_per_mtok, config.output_price_per_mtok
        tokens = (self.prompt_tokens, self.completion_tokens)
        if prompt_price is not None and completion_price is not None and tokens != (None, None):
            prompt, completion = (t or 0 for t in tokens)
            cached = min(self.cached_tokens or 0, prompt)
            cached_price = config.cached_input_price_per_mtok
            cached_price = prompt_price if cached_price is None else cached_price
            cost = (prompt - cached) * prompt_price + cached * cached_price
            cost = (cost + completion * completion_price) / 1e6
        latencies = sorted(self.latencies)
        # The replies the rate is of: those not cut at the output cap.
        whole = self.decisions - self.timeouts - self.rate_limited_timeouts - self.cap_hits
        return {
            "decisions": self.decisions,
            "invalid_decisions": self.invalid_decisions,
            "invalid_decision_rate": self.invalid_decisions / whole if whole else None,
            "cap_hits": self.cap_hits,
            "finish_reasons": dict(sorted(self.finish_reasons.items())),
            "timeouts": self.timeouts,
            "rate_limited_timeouts": self.rate_limited_timeouts,
            "adapter_errors": self.adapter_errors,
            "model_commands_rejected": self.model_commands_rejected,
            "chat_messages": self.chat_messages,
            "prompt_tokens": self.prompt_tokens,
            "cached_tokens": self.cached_tokens,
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
    """A seat a model plays: its system prompt, the teammates who read its chat (those a
    model plays, when the team has chat on), what it carries from one round to the next,
    and its counts. Its `inbox` holds the chat it has not replied to yet, and `since`
    the tick of the last round it replied in, from which on announcements and pings are
    new to it."""

    seat: int
    team: str
    system: str
    chat_readers: int
    level_order: list[str]
    history: deque[HistoryEntry]
    notes: str | None = None
    inbox: list[tuple[int, str]] = field(default_factory=list)
    since: int = 0
    counts: _Counts = field(default_factory=_Counts)


class _Match:
    """A match ready to play: its engine at tick 0 and the state of each seat a model
    plays (every seat but the bots'), whose first messages the preflight sends."""

    def __init__(
        self, config: MatchConfig, recorder: Recorder, interval: int, clocks: Clocks
    ) -> None:
        self.config = config
        self.recorder = recorder
        self.interval = interval
        self.calls = Calls(clocks)
        self.engine = Engine(
            config.seed,
            max_game_secs=config.max_game_secs,
            bot_seats=[n for n, s in enumerate(config.seats) if s.kind == "bot"],
            bot_decide_every_ticks=config.bot_decide_every_ticks,
        )
        self.catalog = Catalog(self.engine.catalog())
        self.seats: dict[int, _Seat] = {}
        models = [n for n, seat in enumerate(config.seats) if seat.kind != "bot"]
        teams = {n: self.catalog.seat(n)["team"] for n in models}
        for n in models:
            info = self.catalog.seat(n)
            mates = sum(teams[m] == info["team"] for m in models) - 1
            readers = mates if config.chat[info["team"]] else 0
            self.seats[n] = _Seat(
                seat=n,
                team=info["team"],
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
        # Each model seat's adapter, once the match plays.
        self.players: dict[int, Adapter] = {}

    def messages(self, seat: int) -> Messages:
        """The messages `seat` would be sent were a round to start now: before the match,
        those of its first round."""
        return _messages(self.seats[seat].system, self._turn(self.seats[seat]))

    def _turn(self, seat: _Seat) -> str:
        """`seat`'s user message now, which carries the chat and the announcements and
        pings since the seat last replied: the newest `MAX_CARRIED_CHAT` messages of it
        and `MAX_CARRIED_ROUNDS` rounds of them."""
        obs = self.engine.observe(seat.seat, seat.since)
        start = self.engine.tick - MAX_CARRIED_ROUNDS * self.interval
        dropped = len(seat.inbox) > MAX_CARRIED_CHAT
        for key in ("announcements", "pings"):
            kept = [entry for entry in obs[key] if entry["tick"] >= start]
            dropped |= len(kept) < len(obs[key])
            obs[key] = kept
        turn = TurnInput(
            obs=obs,
            notes=seat.notes,
            history=list(seat.history),
            chat=seat.inbox[-MAX_CARRIED_CHAT:],
            dropped_since=seat.since / TICKS_PER_SEC if dropped else None,
        )
        return user_message(turn, self.catalog)

    async def play(self, players: dict[int, Adapter]) -> dict[str, Any]:
        """Plays the match, each model seat by its adapter in `players`."""
        self.players = players
        engine, recorder = self.engine, self.recorder
        try:
            recorder.start(self.config, self.catalog, engine)
            recorder.snapshot(engine.snapshot())
            while engine.outcome is None:
                await self._round()
                self._play_to(engine.tick + self.interval)
            result = self._result()
            recorder.finish(result)
        except BaseException as e:
            reason = f"{type(e).__name__}: {e}" if str(e) else type(e).__name__
            try:
                recorder.abort(reason, self._result(abort_reason=reason))
            except Exception as failure:  # noqa: BLE001 - the match's error is the one to raise
                e.add_note(f"recording the abort failed too: {type(failure).__name__}: {failure}")
            raise
        return result

    async def _round(self) -> None:
        engine = self.engine
        tick, secs = engine.tick, engine.game_secs
        turns = []
        for seat in self.seats.values():
            # The chat the message shows: what comes in this round goes after it.
            turns.append((seat, self._turn(seat), len(seat.inbox)))
        seats = [turn[0] for turn in turns]
        started = self.calls.clocks.steady()

        def waiting(failing: list[tuple[int, Completion]]) -> None:
            self.recorder.notice(
                f"{clock(secs)} waiting on {self._where(failing, seats)};"
                f" trying again for up to {OUTAGE_BUDGET_S / 60:g} min"
            )

        attempts = Attempts(len(turns))
        try:
            answers = await self.calls.round(
                [
                    (self.players[seat.seat], _messages(seat.system, user))
                    for seat, user, _ in turns
                ],
                attempts,
                waiting,
            )
        except RoundFailed as failed:
            error = EndpointError(self._failure(failed, seats))
            self._spent(tick, secs, turns, attempts, error)
            raise error from None
        except BaseException as e:
            # Cancelled, as by Ctrl-C, or a call raised: what the calls got was spent all
            # the same.
            self._spent(tick, secs, turns, attempts, e)
            raise
        if again := [
            seat.seat for seat, answer in zip(seats, answers, strict=True) if answer.failed
        ]:
            waited = self.calls.clocks.steady() - started
            self.recorder.notice(
                f"{clock(secs)} {self._endpoints(again)} answered again after {waited:.0f} s"
            )
        # What every call spent counts first, so that a failure transcribing the round
        # loses none of it.
        for seat, answer in zip(seats, answers, strict=True):
            seat.counts.spend([*answer.slept, answer.completion], answer.failed)
        for (seat, user, read), answer in zip(turns, answers, strict=True):
            completion = answer.completion
            seat.counts.decided(completion)
            if not completion.timed_out:
                # A reply, even an invalid one, answered what the message showed; a
                # timeout brought none, so the seat is shown it again next round.
                del seat.inbox[:read]
                seat.since = tick
            decision, issued, shown, results = self._decide(seat, completion)
            if self.config.auto_level:
                auto_level(engine, seat.seat, seat.level_order)
            seat.history.append(HistoryEntry(game_secs=secs, decision=shown, results=results))
            record = CallRecord(
                tick,
                secs,
                seat.system,
                user,
                completion,
                decision,
                issued,
                answer.slept,
                answer.failed,
            )
            self.recorder.call(seat.seat, record)

    def _spent(
        self,
        tick: int,
        secs: float,
        turns: list[tuple[_Seat, str, int]],
        attempts: Attempts,
        stopped: BaseException,
    ) -> None:
        """Counts what the calls of `turns`, a round's seats and user messages in order,
        made in `attempts` before `stopped` ended the round, every seat's first, then
        transcribes each call that got a reply or timed out, its decision issued in no
        command, as the match ends here. A failure transcribing ends it, noted on
        `stopped`, which stays the reason the match ends."""
        for i, (seat, _, _) in enumerate(turns):
            counted = attempts.counted.get(i)
            dropped = attempts.slept[i] if counted is None else [*attempts.slept[i], counted]
            seat.counts.spend(dropped, attempts.failed[i])
        try:
            for i, (seat, user, _) in enumerate(turns):
                completion = attempts.counted.get(i)
                if completion is None:
                    continue
                decision = None
                if not completion.timed_out:
                    decision = parse_decision(completion.text, seat.seat, self.catalog)
                slept, failed = attempts.slept[i], attempts.failed[i]
                record = CallRecord(
                    tick, secs, seat.system, user, completion, decision, [], slept, failed
                )
                self.recorder.call(seat.seat, record)
        except Exception as failure:  # noqa: BLE001 - the round's own end is the one to raise
            stopped.add_note(
                f"transcribing the round failed too: {type(failure).__name__}: {failure}"
            )

    def _failure(self, failed: RoundFailed, seats: list[_Seat]) -> str:
        """Why `failed`, a round's calls of `seats` in order, aborts the match."""
        where = self._where(failed.failures, seats)
        if failed.outage:
            return f"model calls still failing after {OUTAGE_BUDGET_S / 60:g} min: {where}"
        return f"model calls refused: {where}"

    def _where(self, failures: list[tuple[int, Completion]], seats: list[_Seat]) -> str:
        """The seats of `failures`, failed calls of `seats` in order, each as its index
        and its attempt, by endpoint and error."""
        groups: dict[tuple[str, str], list[int]] = {}
        for i, completion in failures:
            n = seats[i].seat
            error = one_line(completion.error or "")
            groups.setdefault((endpoint_name(self.config.seats[n]), error), []).append(n)
        return "; ".join(
            f"{seat_list(ns)} ({name}): {error}" for (name, error), ns in groups.items()
        )

    def _endpoints(self, seats: list[int]) -> str:
        """`seats` by endpoint: `seats 0, 1 (m at URL); seat 6 (stub)`."""
        groups: dict[str, list[int]] = {}
        for n in seats:
            groups.setdefault(endpoint_name(self.config.seats[n]), []).append(n)
        return "; ".join(f"{seat_list(ns)} ({name})" for name, ns in groups.items())

    def _decide(
        self, seat: _Seat, completion: Completion
    ) -> tuple[Decision | None, list[dict[str, Any]], str, list[str]]:
        """Reads `completion` and issues what it decided: what was read, what was issued,
        and the decision and its results as the seat's history shows them."""
        counts = seat.counts
        if completion.timed_out:
            if completion.rate_limited:
                counts.rate_limited_timeouts += 1
            else:
                counts.timeouts += 1
            return None, [], "no reply: the call timed out", []
        capped = completion.finish_reason == "length"
        counts.cap_hits += capped
        decision = parse_decision(completion.text, seat.seat, self.catalog)
        if not decision.valid:
            if capped:
                return decision, [], f"invalid: {CAP_HIT}", []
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
                counts.model_commands_rejected += 1
                results.append(f"{_brief(command)}: rejected, {reason}")
        results += decision.errors
        if decision.notes is not None:
            seat.notes = decision.notes
            if decision.notes_truncated:
                results.append(f"notes: cut to {MAX_NOTES_CHARS} characters")
        if decision.chat and seat.chat_readers:
            counts.chat_messages += 1
            for mate in self.seats.values():
                if mate.team == seat.team and mate is not seat:
                    mate.inbox.append((seat.seat, decision.chat))
            if decision.chat_truncated:
                results.append(f"chat: cut to {MAX_CHAT_CHARS} characters")
        if capped:
            results.append(CAP_HIT)
        return decision, issued, _shown(decision), results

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

    def _result(self, abort_reason: str | None = None) -> dict[str, Any]:
        """The result as the game stands, or, with `abort_reason`, of the match aborted
        for it, its outcome left out."""
        engine, config = self.engine, self.config
        outcome = None if abort_reason is not None else engine.outcome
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
            "abort_reason": abort_reason,
            "duration_secs": engine.game_secs,
            "seed": config.seed,
            "rules_version": self.catalog.raw["rules_version"],
            "balance_version": self.catalog.raw["balance_version"],
            "map_version": self.catalog.raw["map_version"],
            "harness_version": HARNESS_VERSION,
            "config": config.source_text,
            "teams": {"blue": blue, "red": red},
            "seats": seats,
        }


def _messages(system: str, user: str) -> Messages:
    return [{"role": "system", "content": system}, {"role": "user", "content": user}]


def auto_level(engine: Engine, seat: int, level_order: list[str]) -> None:
    """Spends the skill points `seat` has left, each on the first slot to try
    (`_to_try`, by the champion's `level_order`) whose level_up is accepted, as the bots
    spend theirs, under `AUTO_LEVEL_SOURCE`. The runner calls it after each model
    seat's decision, with `auto_level` on, and `verify_replay` to check the replay's."""
    me = engine.observe(seat, engine.tick)["me"]
    ranks = dict(zip("QWER", me["ranks"], strict=True))
    points = me["skill_points"]
    while points > 0:
        for slot in _to_try(level_order, ranks):
            command = {"type": "level_up", "ability": slot}
            if engine.issue(seat, command, source=AUTO_LEVEL_SOURCE) is None:
                ranks[slot] += 1
                points -= 1
                break
        else:
            return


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
