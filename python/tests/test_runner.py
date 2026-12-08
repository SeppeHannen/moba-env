"""The match runner: whole matches played by scripted models, stubs, bots, and a local
OpenAI-compatible server."""

import asyncio
import dataclasses
import itertools
import json
import re
import threading
import time
from collections.abc import Callable, Iterator
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

import httpx
import pytest

from moba_env import HARNESS_VERSION, Engine
from moba_env.catalog import Catalog
from moba_env.llm.actions import MAX_CHAT_CHARS, MAX_NOTES_CHARS
from moba_env.llm.adapter import Completion, Messages, OpenAICompatibleAdapter
from moba_env.llm.config import MatchConfig, SeatConfig, parse_config
from moba_env.llm.errors import ConfigError, EndpointError, PreflightError
from moba_env.llm.players import (
    MAX_OUTAGE_WAIT_S,
    MAX_SLEEP_REDOS,
    OUTAGE_BUDGET_S,
    SLEEP_GAP_S,
    Clocks,
)
from moba_env.llm.record import FileRecorder
from moba_env.llm.runner import CallRecord, run_match

LANES = {"top": "top", "jungle": "mid", "mid": "mid", "bot": "bot", "support": "bot"}
ROLES = list(LANES)
HISTORY = "your recent decisions and results, oldest first:"
RESULT_KEYS = {
    "winner",
    "end_reason",
    "abort_reason",
    "duration_secs",
    "seed",
    "rules_version",
    "balance_version",
    "map_version",
    "harness_version",
    "config",
    "teams",
    "seats",
}
SEAT_KEYS = {
    "seat",
    "team",
    "role",
    "champion",
    "label",
    "kind",
    "kills",
    "deaths",
    "assists",
    "minion_kills",
    "monster_kills",
    "damage_to_champions",
    "gold_earned",
    "objectives",
    "commands_issued",
    "commands_rejected",
    "decisions",
    "invalid_decisions",
    "invalid_decision_rate",
    "cap_hits",
    "finish_reasons",
    "timeouts",
    "rate_limited_timeouts",
    "adapter_errors",
    "model_commands_rejected",
    "chat_messages",
    "prompt_tokens",
    "cached_tokens",
    "completion_tokens",
    "reasoning_tokens",
    "cost_usd",
    "latency_s_mean",
    "latency_s_p95",
}


def push(lane: str) -> str:
    return json.dumps({"standing_order": {"type": "push", "lane": lane}})


def pushers(*, red: str = "stub", max_game_secs: int = 60) -> str:
    """A TOML config whose stub seats push their lanes (the jungler mid, the support bot)."""
    text = f"seed = 1\nmax_game_secs = {max_game_secs}\n"
    for team, kind in (("blue", "stub"), ("red", red)):
        text += f'[teams.{team}]\nkind = "{kind}"\n'
        if kind == "stub":
            text += f"response = '{push('mid')}'\n"
            for role in ("top", "bot", "support"):
                text += f"[teams.{team}.roles.{role}]\nresponse = '{push(LANES[role])}'\n"
    return text


def stubs(*, max_game_secs: int = 60, **fields: Any) -> MatchConfig:
    """Ten stub seats that reply `{}`, for tests that pass their own adapters."""
    seats = [SeatConfig(kind="stub", label="stub", response="{}") for _ in range(10)]
    return MatchConfig(seed=1, max_game_secs=max_game_secs, seats=seats, **fields)


def completion(text: str | None = "{}", **fields: Any) -> Completion:
    values: dict[str, Any] = {
        "text": text,
        "reasoning": None,
        "latency_s": 0.0,
        "prompt_tokens": None,
        "completion_tokens": None,
        "reasoning_tokens": None,
        "error": None,
        "timed_out": False,
        "attempts": 1,
    }
    return Completion(**{**values, **fields})


class Scripted:
    """A model that answers with `replies` in turn (the last repeats), each after the
    delay of its call in `delays` (the last repeats); call `fail_on` raises. It keeps
    every user message it is sent, how many calls it answered, and whether a call of it
    was cancelled."""

    def __init__(
        self,
        *replies: str | Completion,
        delays: tuple[float, ...] = (0.0,),
        fail_on: int | None = None,
    ) -> None:
        self.replies = replies or ("{}",)
        self.delays = delays
        self.fail_on = fail_on
        self.users: list[str] = []
        self.answered = 0
        self.cancelled = False
        self.closed = False

    async def complete(self, messages: Messages) -> Completion:
        self.users.append(messages[-1]["content"])
        n = len(self.users)
        if n == self.fail_on:
            raise RuntimeError("boom")
        try:
            await asyncio.sleep(self.delays[min(n, len(self.delays)) - 1])
        except asyncio.CancelledError:
            self.cancelled = True
            raise
        reply = self.replies[min(n, len(self.replies)) - 1]
        self.answered += 1
        return reply if isinstance(reply, Completion) else completion(reply)

    async def drop_connections(self) -> None:
        pass

    async def aclose(self) -> None:
        self.closed = True


def scripted(**seats: Scripted) -> dict[int, Scripted]:
    """A `Scripted()` for every seat, but those given as `s<n>=...`."""
    models = {n: Scripted() for n in range(10)}
    models.update({int(name[1:]): model for name, model in seats.items()})
    return models


class Recording:
    """A recorder that keeps all it is handed, and its calls in order in `log`."""

    def __init__(self) -> None:
        self.log: list[tuple[str, Any]] = []
        self.engine: Engine | None = None
        self.entries: list[dict[str, Any]] = []
        self.event_list: list[dict[str, Any]] = []
        self.snaps: list[dict[str, Any]] = []
        self.calls: list[tuple[int, CallRecord]] = []
        self.result: dict[str, Any] | None = None
        self.aborted: tuple[str, dict[str, Any]] | None = None
        self.notices: list[str] = []

    def start(self, config: MatchConfig, catalog: Catalog, engine: Engine) -> None:
        self.log.append(("start", None))
        self.engine = engine

    def notice(self, text: str) -> None:
        self.notices.append(text)

    def commands(self, entries: list[dict[str, Any]]) -> None:
        self.log.append(("commands", [e["tick"] for e in entries]))
        self.entries += entries

    def events(self, entries: list[dict[str, Any]]) -> None:
        self.log.append(("events", [e["tick"] for e in entries]))
        self.event_list += entries

    def snapshot(self, snap: dict[str, Any]) -> None:
        self.log.append(("snapshot", snap["tick"]))
        self.snaps.append(snap)

    def call(self, seat: int, record: CallRecord) -> None:
        self.log.append(("call", seat))
        self.calls.append((seat, record))

    def finish(self, result: dict[str, Any]) -> None:
        self.log.append(("finish", None))
        self.result = result

    def abort(self, reason: str, result: dict[str, Any]) -> None:
        self.log.append(("abort", None))
        self.aborted = (reason, result)

    @property
    def game(self) -> Engine:
        assert self.engine is not None
        return self.engine


def play(config: MatchConfig, **kwargs: Any) -> tuple[dict[str, Any], Recording]:
    recorder = Recording()
    result = asyncio.run(run_match(config, recorder=recorder, **kwargs))
    return result, recorder


def history(user: str) -> list[str]:
    """The history lines of a user message."""
    lines = user.splitlines()
    if HISTORY not in lines:
        return []
    start = lines.index(HISTORY) + 1
    end = next(i for i in range(start, len(lines)) if not re.match(r"\d+:\d\d ", lines[i]))
    return lines[start:end]


def test_stub_match_runs_to_time_cap() -> None:
    config = parse_config(pushers())
    result, rec = play(config)
    assert set(result) == RESULT_KEYS
    assert (result["end_reason"], result["duration_secs"]) == ("time_cap", 60.0)
    assert result["winner"] in ("blue", "red", None)
    assert (result["seed"], result["config"]) == (1, config.source_text)
    catalog = rec.game.catalog()
    assert (result["rules_version"], result["balance_version"], result["map_version"]) == (
        catalog["rules_version"],
        catalog["balance_version"],
        catalog["map_version"],
    )
    assert result["harness_version"] == HARNESS_VERSION
    blue, red = rec.game.team_stats()
    assert result["teams"] == {"blue": blue, "red": red}
    seats = result["seats"]
    assert all(set(seat) == SEAT_KEYS for seat in seats)
    assert [(s["seat"], s["team"], s["role"], s["champion"]) for s in seats] == [
        (s["seat"], s["team"], s["role"], s["champion"]) for s in catalog["seats"]
    ]
    assert [(s["kind"], s["label"]) for s in seats] == [("stub", "stub")] * 10
    assert [s["decisions"] for s in seats] == [15] * 10
    assert [(s["invalid_decisions"], s["invalid_decision_rate"]) for s in seats] == [(0, 0.0)] * 10
    assert all(s[key] is None for s in seats for key in ("prompt_tokens", "cost_usd"))
    assert {(type(s["latency_s_mean"]), type(s["latency_s_p95"])) for s in seats} == {
        (float, float)
    }
    for seat, stats in zip(seats, rec.game.seat_stats(), strict=True):
        assert stats.items() <= seat.items()
    assert [seat for seat, _ in rec.calls] == list(range(10)) * 15
    assert [record.tick for _, record in rec.calls[::10]] == list(range(0, 1200, 80))
    assert rec.result == result
    json.dumps(result)


def test_all_bot_match_is_the_engine_match() -> None:
    """Rounds without a model call, the drains, and the snapshots change nothing: ten bot
    seats play the match the engine's bots play alone."""
    bots = 'seed = 2\nmax_game_secs = 300\n[teams.blue]\nkind = "bot"\n[teams.red]\nkind = "bot"'
    result, rec = play(parse_config(bots))
    engine = Engine(2, max_game_secs=300, bot_seats=range(10))
    while engine.outcome is None:
        engine.advance(1000)
    assert result["end_reason"] == "time_cap" and rec.calls == []
    assert rec.snaps[-1]["hash"] == engine.state_hash()
    assert rec.entries == engine.drain_command_log()


def test_chat_reaches_teammates_next_round_only() -> None:
    models = scripted(s0=Scripted('{"chat": "gank top at 0:30"}', "{}"))
    result, _ = play(stubs(max_game_secs=12), adapters=models)
    line = 'seat 0 blue top gravel: "gank top at 0:30"'
    for n in range(1, 5):
        assert [line in user.splitlines() for user in models[n].users] == [False, True, False]
    for n in range(5, 10):
        assert not any("gank top" in user for user in models[n].users)
    assert not any("team chat" in user for user in models[0].users)
    assert [s["chat_messages"] for s in result["seats"]] == [1] + [0] * 9


def test_a_seat_whose_call_timed_out_reads_what_it_missed_next_round() -> None:
    """Seat 0 chats and pings in the first round. Seat 1's call of the second round,
    which shows both, times out, so its third shows them again, as does no other's:
    seat 2's invalid reply, like seat 3's valid one, was a reply to them."""
    chat = json.dumps(
        {
            "chat": "ember now",
            "actions": [{"type": "ping", "point": "ember pit", "kind": "objective"}],
        }
    )
    models = scripted(
        s0=Scripted(chat, "{}"),
        s1=Scripted("{}", TIMED_OUT, "{}"),
        s2=Scripted("{}", "nonsense", "{}"),
    )
    play(stubs(max_game_secs=16), adapters=models)

    def shown(n: int) -> list[tuple[bool, bool]]:
        return [("ember now" in u, "pinged objective" in u) for u in models[n].users]

    assert shown(1) == [(False, False), (True, True), (True, True), (False, False)]
    for n in (2, 3):
        assert shown(n) == [(False, False), (True, True), (False, False), (False, False)]


@pytest.mark.parametrize("chat", [True, False])
def test_a_seat_long_without_a_reply_is_shown_only_the_newest_chat_and_events(
    chat: bool,
) -> None:
    """Seat 1 replies in the first two rounds, then its calls time out, while its
    teammates chat and seat 0 pings every round. Its messages carry the newest 20 chat
    messages and the pings of the last 5 rounds, and say so once older ones are left
    out: 7 rounds after its last reply, at 0:04, for the pings alone with chat off."""

    def chatty(n: int) -> Scripted:
        ping = [{"type": "ping", "point": "ember pit", "kind": "objective"}] * (n == 0)
        return Scripted(*(json.dumps({"chat": f"s{n} r{r}", "actions": ping}) for r in range(12)))

    models = scripted(**{f"s{n}": chatty(n) for n in (0, 2, 3, 4)})
    models[1] = Scripted("{}", "{}", TIMED_OUT)
    play(stubs(max_game_secs=48, chat={"blue": chat, "red": True}), adapters=models)
    users = models[1].users
    assert len(users) == 12
    note = "older chat and events since 0:04 were dropped"
    for r, user in enumerate(users):
        # The rounds whose chat and pings it has not replied to, the newest 5 of them.
        rounds = [0] if r == 1 else list(range(max(1, r - 5), r))
        shown = sorted({int(k) for k in re.findall(r'"s\d r(\d+)"', user)})
        assert shown == (rounds if chat else []), r
        assert len(re.findall(r'"s\d r\d+"', user)) == 4 * len(rounds) * chat, r
        assert user.count("pinged objective") == len(rounds), r
        assert (note in user.splitlines()) == (r >= 7), r


def test_chat_off_team_delivers_nothing() -> None:
    models = {n: Scripted(f'{{"chat": "from seat {n}"}}') for n in range(10)}
    result, rec = play(stubs(max_game_secs=12, chat={"blue": False, "red": True}), adapters=models)
    for n in range(5):
        others = [f"from seat {m}" for m in range(10) if m != n]
        assert not any(o in user or "team chat" in user for o in others for user in models[n].users)
    for n in range(5, 10):
        mates = [f'"from seat {m}"' for m in range(5, 10) if m != n]
        assert all(mate in models[n].users[1] for mate in mates)
        assert not any(f"from seat {m}" in models[n].users[1] for m in range(5))
    assert [s["chat_messages"] for s in result["seats"]] == [0] * 5 + [3] * 5
    systems = {seat: record.system_prompt for seat, record in rec.calls}
    assert all("Team chat is off for this match" in systems[n] for n in range(5))
    assert not any("Team chat is off" in systems[n] for n in range(5, 10))


def test_chat_is_read_only_by_teammates_a_model_plays() -> None:
    """Bots do not read chat: a seat whose only teammates are bots has chat off, and
    the others are told how many teammates read theirs."""
    seats = [SeatConfig(kind="bot", label="bot") for _ in range(10)]
    for n in (0, 1, 2, 5):
        seats[n] = SeatConfig(kind="stub", label="stub", response="{}")
    config = MatchConfig(seed=1, max_game_secs=8, seats=seats)
    long = json.dumps({"chat": "x" * (MAX_CHAT_CHARS + 50)})
    models = {n: Scripted(f'{{"chat": "from seat {n}"}}') for n in (0, 1, 2)}
    models[5] = Scripted(long)
    result, rec = play(config, adapters=models)
    systems = {seat: record.system_prompt for seat, record in rec.calls}
    assert all("read by 2 of your 4 teammates" in systems[n] for n in (0, 1, 2))
    assert "Team chat is off for this match" in systems[5]
    assert all(f'"from seat {m}"' in models[0].users[1] for m in (1, 2))
    assert [s["chat_messages"] for s in result["seats"]] == [2, 2, 2] + [0] * 7
    # The lone model seat's chat is dropped, so nothing was cut.
    assert history(models[5].users[1]) == [f'0:00 {{"chat": "{"x" * MAX_CHAT_CHARS}"}}']


def test_invalid_output_keeps_order_and_counts() -> None:
    cut = '{"standing_order": {"type": "hold"}, "actions": [{"type": "rec'
    models = scripted(s0=Scripted(push("top"), "I will keep pushing top.", cut))
    result, rec = play(stubs(), adapters=models)
    seat = result["seats"][0]
    assert (seat["decisions"], seat["invalid_decisions"]) == (15, 14)
    assert seat["invalid_decision_rate"] == 14 / 15
    assert rec.game.observe(0)["me"]["order"] == {"type": "push", "lane": "top"}
    issued = [e["command"] for e in rec.entries if e["seat"] == 0 and e["source"] == "agent"]
    assert issued == [{"type": "push", "lane": "top"}]
    assert history(models[0].users[2])[-1] == "0:04 invalid: no JSON object found"
    assert history(models[0].users[3])[-1] == "0:08 invalid: reply cut off inside a JSON object"
    records = [record for n, record in rec.calls if n == 0]
    assert records[1].decision is not None and not records[1].decision.valid
    assert records[1].issued == []


def test_a_decision_without_an_order_keeps_the_current_one() -> None:
    potion = '{"actions": [{"type": "use_potion"}]}'
    models = scripted(s0=Scripted(push("top"), potion, '{"standing_order": null}'))
    _, rec = play(stubs(max_game_secs=12), adapters=models)
    issued = [e["command"] for e in rec.entries if e["seat"] == 0 and e["source"] == "agent"]
    assert issued == [{"type": "push", "lane": "top"}, {"type": "use_potion"}]
    assert rec.game.observe(0)["me"]["order"] == {"type": "push", "lane": "top"}


def test_timeouts_counted() -> None:
    timeout = completion(None, error="timed out after 120 s", timed_out=True, latency_s=120.0)
    models = scripted(s3=Scripted(push("bot"), timeout))
    result, rec = play(stubs(), adapters=models)
    seat = result["seats"][3]
    assert (seat["decisions"], seat["timeouts"]) == (15, 14)
    assert (seat["invalid_decisions"], seat["adapter_errors"], seat["model_commands_rejected"]) == (
        0,
        0,
        0,
    )
    # Latency is of the one reply.
    assert (seat["latency_s_mean"], seat["latency_s_p95"]) == (0.0, 0.0)
    assert history(models[3].users[2])[-1] == "0:04 no reply: the call timed out"
    assert rec.game.observe(3)["me"]["order"] == {"type": "push", "lane": "bot"}
    # The harness still spends the skill points of a seat whose call timed out.
    assert rec.game.observe(3)["me"]["skill_points"] == 0
    records = [record for n, record in rec.calls if n == 3]
    assert all(r.decision is None and r.issued == [] for r in records[1:])
    assert records[1].completion is not None and records[1].completion.timed_out


CUT = "your reply hit the output token cap"


def test_a_reply_cut_at_the_output_cap_is_a_cap_hit() -> None:
    """A reply that hit the cap is told so, and counts as a cap hit, apart from the
    invalid replies: cut short of its JSON it issues nothing; whole, it issues what it
    decided. Neither counts in the invalid decisions' rate."""
    cut = completion('{"standing_order": {"type": "push", "lane": "to', finish_reason="length")
    whole = completion(push("top"), finish_reason="length")
    models = scripted(
        s0=Scripted(cut, whole, completion(push("mid"), finish_reason="stop"), "nonsense")
    )
    result, rec = play(stubs(max_game_secs=16), adapters=models)
    seat = result["seats"][0]
    assert (seat["decisions"], seat["cap_hits"], seat["invalid_decisions"]) == (4, 2, 1)
    assert seat["invalid_decision_rate"] == 1 / 2
    assert seat["finish_reasons"] == {"length": 2, "stop": 1}
    assert history(models[0].users[1]) == [f"0:00 invalid: {CUT}"]
    assert history(models[0].users[2])[-1] == (
        f'0:04 {{"standing_order": {{"type": "push", "lane": "top"}}}} -> push top: accepted; {CUT}'
    )
    assert not any(CUT in line for line in history(models[0].users[3])[-1:])
    issued = [e["command"] for e in rec.entries if e["seat"] == 0 and e["source"] == "agent"]
    assert issued == [{"type": "push", "lane": "top"}, {"type": "push", "lane": "mid"}]
    assert result["seats"][1]["finish_reasons"] == {}


def test_timeouts_that_waited_on_a_rate_limit_are_counted_apart() -> None:
    """A call whose deadline went on waiting out HTTP 429s timed out for its provider's
    limit, not its model's speed."""
    limited = completion(
        None,
        error="timed out after 120 s; last error: HTTP 429",
        timed_out=True,
        rate_limited=True,
        latency_s=120.0,
    )
    models = scripted(s0=Scripted(limited, TIMED_OUT, push("top"), limited))
    result, _ = play(stubs(max_game_secs=16), adapters=models)
    seat = result["seats"][0]
    assert (seat["decisions"], seat["timeouts"], seat["rate_limited_timeouts"]) == (4, 1, 2)
    assert seat["invalid_decision_rate"] == 0.0


def test_latency_is_of_the_calls_that_brought_a_reply() -> None:
    """A timeout's latency is its deadline, not how long its model took."""
    models = scripted(
        s0=Scripted(completion("{}", latency_s=3.0), TIMED_OUT, completion("{}", latency_s=5.0)),
        s1=Scripted(TIMED_OUT),
    )
    result, _ = play(stubs(max_game_secs=12), adapters=models)
    zero, one = result["seats"][:2]
    assert (zero["latency_s_mean"], zero["latency_s_p95"]) == (4.0, 5.0)
    assert (one["latency_s_mean"], one["latency_s_p95"]) == (None, None)


@pytest.mark.parametrize(("cached_price", "cost"), [(0.1, 200 + 80 + 1000), (None, 1000 + 1000)])
def test_cached_prompt_tokens_cost_their_price(cached_price: float | None, cost: int) -> None:
    """1,000 prompt tokens, 800 of them served from the cache, and 100 completion tokens,
    at $1, $0.10 cached, and $10 a million: without a cached price every prompt token
    costs the input price, an upper bound."""
    reply = completion(push("top"), prompt_tokens=1000, cached_tokens=800, completion_tokens=100)
    config = stubs(max_game_secs=8)
    priced = dataclasses.replace(
        config.seats[3],
        input_price_per_mtok=1.0,
        output_price_per_mtok=10.0,
        cached_input_price_per_mtok=cached_price,
    )
    config = dataclasses.replace(config, seats=[*config.seats[:3], priced, *config.seats[4:]])
    result, _ = play(config, adapters=scripted(s3=Scripted(reply)))
    seat = result["seats"][3]
    assert (seat["prompt_tokens"], seat["cached_tokens"], seat["completion_tokens"]) == (
        2000,
        1600,
        200,
    )
    assert seat["cost_usd"] == pytest.approx(2 * cost / 1e6)
    assert result["seats"][2]["cached_tokens"] is None


def test_invalid_rate_counts_only_replies() -> None:
    """Timeouts bring no reply to read, so they do not dilute the rate of replies that
    could not be read."""
    timeout = completion(None, error="timed out after 120 s", timed_out=True)
    models = scripted(
        s0=Scripted("nonsense", timeout, "{}", timeout),
        s1=Scripted(timeout, "{}", "nonsense", "{}"),
        s2=Scripted(timeout),
    )
    result, _ = play(stubs(max_game_secs=16), adapters=models)
    rates = [seat["invalid_decision_rate"] for seat in result["seats"][:3]]
    assert rates == [1 / 2, 1 / 3, None]
    assert [seat["decisions"] for seat in result["seats"][:3]] == [4, 4, 4]


def failed(status: int | None, body: str = "") -> Completion:
    """A call that failed, as the adapter reports one that ended on HTTP `status` (`None`
    for a connection error)."""
    if status is not None and 300 <= status < 500 and status not in (408, 429):
        return completion(None, error=f"HTTP {status}: {body}", status=status)
    last = "ConnectError: refused" if status is None else f"HTTP {status}"
    return completion(None, error=f"gave up after 5 attempts; last error: {last}", status=status)


def test_a_failed_call_is_made_again_in_its_round() -> None:
    """A 503 for two tries, then a reply: the round makes the call again, the game
    waiting, so the seat plays the match it would have played; only `adapter_errors`
    shows the outage, and the model is told nothing of it."""
    clock = Clock()
    models = scripted(s3=Scripted(failed(503), failed(503), push("bot")))
    result, rec = play(stubs(), adapters=models, clocks=clock.clocks)
    awake, _ = play(stubs(), adapters=scripted(s3=Scripted(push("bot"))))
    seat = result["seats"][3]
    assert seat["adapter_errors"] == 2
    assert {**seat, "adapter_errors": 0} == awake["seats"][3]
    assert {**result, "seats": None} == {**awake, "seats": None}
    assert result["seats"][:3] + result["seats"][4:] == awake["seats"][:3] + awake["seats"][4:]
    assert (seat["decisions"], seat["timeouts"], seat["invalid_decisions"]) == (15, 0, 0)
    assert len(models[3].users) == 17 and models[3].users[0] == models[3].users[2]
    assert clock.waits == [1.0, 2.0]
    records = [record for n, record in rec.calls if n == 3]
    assert records[0].failed == [failed(503)] * 2 and records[0].completion.text == push("bot")
    assert all(record.failed == [] for record in records[1:])
    assert not any("HTTP" in user for user in models[3].users)


def test_a_round_waiting_on_its_provider_says_so_and_when_it_answers_again() -> None:
    """Seats 3 and 4 fail in the second round, seat 4 for longer: the round says once
    that it waits on them, by endpoint and error, and once that they answered again."""
    clock = Clock()
    models = scripted(
        s3=Scripted("{}", failed(503), "{}"),
        s4=Scripted("{}", failed(None), failed(503), "{}"),
    )
    rec = Recording()
    asyncio.run(
        run_match(stubs(max_game_secs=8), recorder=rec, adapters=models, clocks=clock.clocks)
    )
    waiting = (
        "0:04 waiting on seat 3 (stub): gave up after 5 attempts; last error: HTTP 503;"
        " seat 4 (stub): gave up after 5 attempts; last error: ConnectError: refused;"
        " trying again for up to 15 min"
    )
    assert rec.notices == [waiting, "0:04 seats 3, 4 (stub) answered again after 3 s"]
    assert clock.waits == [1.0, 2.0]


@pytest.mark.parametrize("status", [408, 429, 500, 503, None])
def test_failures_making_the_call_again_can_mend_are_made_again(status: int | None) -> None:
    clock = Clock()
    models = scripted(s1=Scripted(failed(status), "{}"))
    result, _ = play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    assert (result["end_reason"], result["seats"][1]["adapter_errors"]) == ("time_cap", 1)


@pytest.mark.parametrize("status", [301, 302, 307, 308, 400, 401, 403, 404, 422])
def test_a_call_refused_for_its_request_aborts_the_match_at_once(status: int) -> None:
    """A redirect, which says the base URL is wrong, or a 4xx refusing the request: made
    again it would only be refused again."""
    clock = Clock()
    models = scripted(s1=Scripted(failed(status, "no")))
    with pytest.raises(EndpointError) as raised:
        play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    assert str(raised.value) == f"model calls refused: seat 1 (stub): HTTP {status}: no"
    assert clock.waits == [] and len(models[1].users) == 1


# The 402s OpenRouter documents (https://openrouter.ai/docs/api_reference/limits): its
# in-flight spending budget, full while many requests run at once, clears as they settle,
# and its 402 says when to try again; a request that costs more than the whole budget
# would be refused again, and its 402 does not.
IN_FLIGHT_402 = {
    "error": {
        "code": 402,
        "message": (
            "This request would exceed your available credits given your current in-flight"
            " requests. Retry after in-flight requests settle, or add credits."
        ),
        "metadata": {
            "reason": "in_flight_budget_exhausted",
            "limit_source": "openrouter_in_flight_budget",
            "remedy_hint": "Retry after your in-flight requests settle (see the Retry-After"
            " header).",
        },
    }
}
TOO_COSTLY_402 = {
    "error": {
        "code": 402,
        "message": "This request's estimated cost exceeds your available credits.",
        "metadata": {"reason": "weight_exceeds_budget", "limit_source": "openrouter_credits"},
    }
}


def answering(
    responses: list[httpx.Response],
    then: Callable[[], httpx.Response] = lambda: httpx.Response(200, json=answer("{}")),
) -> tuple[OpenAICompatibleAdapter, list[float]]:
    """A real adapter with one retry, whose provider sends `responses` in turn and then
    what `then` makes (a `{}` reply) to each request after them, and the waits its own
    retries made."""
    waits: list[float] = []

    async def wait(secs: float) -> None:
        waits.append(secs)

    left = iter(responses)

    def respond(request: httpx.Request) -> httpx.Response:
        response = next(left, None)
        return then() if response is None else response

    model = OpenAICompatibleAdapter(
        base_url="https://api.example/v1",
        model="m",
        api_key_env=None,
        retries=1,
        transport=httpx.MockTransport(respond),
        sleep=wait,
    )
    return model, waits


def test_a_402_with_retry_after_is_waited_out_and_the_call_made_again() -> None:
    """A 402 that says when to try again is a wait, not a refusal: the adapter's retry
    waits its `Retry-After`, and once the adapter gives up, the round makes the call
    again, so the seat plays on and only `adapter_errors` shows it."""
    in_flight = httpx.Response(402, json=IN_FLIGHT_402, headers={"Retry-After": "7"})
    model, waits = answering([in_flight, in_flight])
    clock = Clock()
    result, rec = play(stubs(max_game_secs=4), adapters={1: model}, clocks=clock.clocks)
    seat = result["seats"][1]
    assert result["end_reason"] == "time_cap"
    assert (seat["adapter_errors"], seat["invalid_decisions"], seat["timeouts"]) == (1, 0, 0)
    assert waits == [7.0] and clock.waits == [1.0]
    record = next(record for n, record in rec.calls if n == 1)
    [given_up] = record.failed
    assert given_up.error is not None
    assert given_up.error.startswith("gave up after 2 attempts; last error: HTTP 402: ")
    assert "in_flight_budget_exhausted" in given_up.error and given_up.rate_limited
    assert record.completion.text == "{}"


def test_a_402_without_retry_after_aborts_the_match_at_once() -> None:
    """A 402 that does not say when to try again, as for a request that costs more than
    the account can spend or credits run out, would only be refused again."""
    model, waits = answering([httpx.Response(402, json=TOO_COSTLY_402)])
    clock = Clock()
    with pytest.raises(EndpointError) as raised:
        play(stubs(max_game_secs=4), adapters={1: model}, clocks=clock.clocks)
    assert str(raised.value).startswith("model calls refused: seat 1 (stub): HTTP 402: ")
    assert "weight_exceeds_budget" in str(raised.value)
    assert waits == [] and clock.waits == []


def test_a_402_with_retry_after_still_failing_past_the_outage_budget_aborts_as_an_outage() -> None:
    """A 402 that keeps saying when to try again is waited out for as long as an outage
    is, then aborts the match as an outage does, not as a refusal."""
    model, waits = answering(
        [], then=lambda: httpx.Response(402, json=IN_FLIGHT_402, headers={"Retry-After": "7"})
    )
    clock = Clock()
    with pytest.raises(EndpointError) as raised:
        play(stubs(max_game_secs=4), adapters={1: model}, clocks=clock.clocks)
    assert str(raised.value).startswith(
        "model calls still failing after 15 min:"
        " seat 1 (stub): gave up after 2 attempts; last error: HTTP 402: "
    )
    assert OUTAGE_BUDGET_S <= sum(clock.waits) < OUTAGE_BUDGET_S + MAX_OUTAGE_WAIT_S
    # Each try of the call waited out the header once, between its two attempts.
    assert set(waits) == {7.0} and len(waits) == len(clock.waits) + 1


@pytest.mark.parametrize("status", [400, 401, 403, 404])
def test_another_4xx_with_retry_after_is_still_refused_at_once(status: int) -> None:
    """Only a 402 that says when to try again is a wait; any other refusal is one,
    whatever headers it carries."""
    body = {"error": {"code": status, "message": "no"}}
    model, waits = answering([httpx.Response(status, json=body, headers={"Retry-After": "7"})])
    clock = Clock()
    with pytest.raises(EndpointError) as raised:
        play(stubs(max_game_secs=4), adapters={1: model}, clocks=clock.clocks)
    assert str(raised.value).startswith(f"model calls refused: seat 1 (stub): HTTP {status}: ")
    assert waits == [] and clock.waits == []


def test_calls_failing_past_the_outage_budget_abort_the_match() -> None:
    """A provider down for good: the round keeps making seat 2's and seat 6's calls
    again, the waits doubling to a minute, until 15 minutes are spent, then aborts."""
    clock = Clock()
    models = scripted(s2=Scripted(failed(503)), s6=Scripted("{}", failed(None)))
    rec = Recording()
    with pytest.raises(EndpointError) as raised:
        asyncio.run(run_match(stubs(), recorder=rec, adapters=models, clocks=clock.clocks))
    assert str(raised.value) == (
        "model calls still failing after 15 min:"
        " seat 2 (stub): gave up after 5 attempts; last error: HTTP 503"
    )
    assert OUTAGE_BUDGET_S <= sum(clock.waits) < OUTAGE_BUDGET_S + MAX_OUTAGE_WAIT_S
    assert clock.waits[:7] == [1, 2, 4, 8, 16, 32, MAX_OUTAGE_WAIT_S]
    assert set(clock.waits[6:]) == {MAX_OUTAGE_WAIT_S}
    assert rec.aborted is not None
    reason, result = rec.aborted
    assert reason == f"EndpointError: {raised.value}"
    assert (result["end_reason"], result["abort_reason"]) == ("aborted", reason)
    assert result["duration_secs"] == 0.0
    # The other seats' calls of the round are transcribed, issuing nothing; each of seat
    # 2's attempts counts as an adapter error.
    assert [n for n, _ in rec.calls] == [n for n in range(10) if n != 2]
    assert all(record.issued == [] for _, record in rec.calls)
    assert result["seats"][2]["adapter_errors"] == len(models[2].users)
    # Seat 6 failed only in the second round, which is never reached.
    assert len(models[6].users) == 1


def spent(text: str | None = "{}") -> Completion:
    return completion(text, prompt_tokens=100, completion_tokens=10)


def test_an_aborted_round_counts_and_transcribes_what_its_calls_spent() -> None:
    """In the second round seat 0's provider fails it, then refuses it, which aborts the
    match. What the round's other calls got still spent tokens: each counts in its seat,
    as seat 4's attempt its provider failed and seat 0's two count in `adapter_errors`,
    and each reply or timeout is transcribed, its decision issued in no command."""
    clock = Clock()
    models = scripted(
        s0=Scripted(spent(), failed(503), failed(401)),
        s1=Scripted(spent(), spent(push("top"))),
        s2=Scripted(spent(), TIMED_OUT),
        s4=Scripted(spent(), failed(503), spent()),
        **{f"s{n}": Scripted(spent()) for n in (3, 5, 6, 7, 8, 9)},
    )
    config = stubs(max_game_secs=8)
    config.seats[1] = dataclasses.replace(
        config.seats[1], input_price_per_mtok=1.0, output_price_per_mtok=2.0
    )
    rec = Recording()
    with pytest.raises(EndpointError):
        asyncio.run(run_match(config, recorder=rec, adapters=models, clocks=clock.clocks))
    assert rec.aborted is not None
    seats = rec.aborted[1]["seats"]
    assert [s["decisions"] for s in seats] == [1] * 10
    assert [s["adapter_errors"] for s in seats] == [2, 0, 0, 0, 1, 0, 0, 0, 0, 0]
    assert [s["prompt_tokens"] for s in seats] == [100, 200, 100] + [200] * 7
    assert [s["completion_tokens"] for s in seats] == [10, 20, 10] + [20] * 7
    assert seats[1]["cost_usd"] == (200 * 1.0 + 20 * 2.0) / 1e6
    assert [s["timeouts"] for s in seats] == [0] * 10
    last = [(n, record) for n, record in rec.calls if record.tick == 80]
    assert [n for n, _ in last] == [1, 2, 3, 4, 5, 6, 7, 8, 9]
    assert all(record.issued == [] for _, record in last)
    (_, one), (_, two), _, (_, four), *_ = last
    assert one.decision is not None
    assert one.decision.standing_order == {"type": "push", "lane": "top"}
    assert two.completion.timed_out and two.decision is None
    assert four.failed == [failed(503)] and four.completion == spent()
    assert not [e for e in rec.entries if e["tick"] == 80 and e["source"] == "agent"]


def test_an_aborted_round_counts_every_seat_though_transcribing_it_fails() -> None:
    """The disk fills as the round seat 0's provider refused is transcribed: the match
    still aborts for the refusal, noting the disk, and the round's calls count in every
    seat though the transcription stopped at seat 1's."""
    models = scripted(
        s0=Scripted(spent(), failed(401, "no")),
        **{f"s{n}": Scripted(spent()) for n in range(1, 10)},
    )
    rec = Raising("call", OSError("disk full"), at=80)
    with pytest.raises(EndpointError) as raised:
        asyncio.run(run_match(stubs(max_game_secs=8), recorder=rec, adapters=models))
    assert str(raised.value) == "model calls refused: seat 0 (stub): HTTP 401: no"
    assert raised.value.__notes__ == ["transcribing the round failed too: OSError: disk full"]
    assert rec.aborted is not None and rec.aborted[0] == f"EndpointError: {raised.value}"
    seats = rec.aborted[1]["seats"]
    assert [s["prompt_tokens"] for s in seats] == [100] + [200] * 9
    assert [s["adapter_errors"] for s in seats] == [1] + [0] * 9
    assert [n for n, record in rec.calls if record.tick == 80] == [1]


def test_a_round_whose_transcription_fails_counts_every_seat() -> None:
    """The disk fills as the second round is transcribed: the match aborts for it, and
    the round's calls count in every seat though the transcription stopped at seat 0's,
    whose decision alone was issued."""
    models = {n: Scripted(spent()) for n in range(10)}
    rec = Raising("call", OSError("disk full"), at=80)
    with pytest.raises(OSError, match="disk full"):
        asyncio.run(run_match(stubs(max_game_secs=8), recorder=rec, adapters=models))
    assert rec.aborted is not None
    seats = rec.aborted[1]["seats"]
    assert [s["prompt_tokens"] for s in seats] == [200] * 10
    assert [s["decisions"] for s in seats] == [2] + [1] * 9


def test_a_cancelled_round_counts_and_transcribes_the_calls_it_got() -> None:
    """Ctrl-C or SIGTERM cancels the match while seat 9's second call is out: the
    others' replies of the round spent tokens, so each counts in its seat and is
    transcribed, issuing nothing; seat 9's call, cut off, brought nothing to count."""
    models = scripted(
        **{f"s{n}": Scripted(spent()) for n in range(9)},
        s9=Scripted(spent(), delays=(0.0, 3600.0)),
    )
    rec = Recording()

    async def go() -> None:
        task = asyncio.create_task(run_match(stubs(), recorder=rec, adapters=models))
        while len(models[9].users) < 2 or any(models[n].answered < 2 for n in range(9)):
            await asyncio.sleep(0.01)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task

    asyncio.run(go())
    assert rec.aborted is not None and rec.aborted[0] == "CancelledError"
    seats = rec.aborted[1]["seats"]
    assert [s["prompt_tokens"] for s in seats] == [200] * 9 + [100]
    assert [s["decisions"] for s in seats] == [1] * 10
    last = [(n, record) for n, record in rec.calls if record.tick == 80]
    assert [n for n, _ in last] == list(range(9))
    assert all(record.issued == [] for _, record in last)
    assert models[9].cancelled


def test_a_round_cancelled_while_it_waits_on_a_failing_call_counts_its_attempts() -> None:
    """Cancelled as the round waits to make seat 0's failed call again: the attempt its
    provider failed counts in `adapter_errors`, and the other seats' replies count and
    are transcribed."""
    models = scripted(
        s0=Scripted(spent(), failed(503)),
        **{f"s{n}": Scripted(spent()) for n in range(1, 10)},
    )
    rec = Recording()
    clock = Interrupting()
    with pytest.raises(asyncio.CancelledError):
        asyncio.run(
            run_match(stubs(max_game_secs=8), recorder=rec, adapters=models, clocks=clock.clocks)
        )
    assert rec.aborted is not None and rec.aborted[0] == "CancelledError"
    assert clock.waits == [1.0]
    seats = rec.aborted[1]["seats"]
    assert [s["adapter_errors"] for s in seats] == [1] + [0] * 9
    assert [s["prompt_tokens"] for s in seats] == [100] + [200] * 9
    assert [n for n, record in rec.calls if record.tick == 80] == list(range(1, 10))


def test_an_outage_shared_by_several_seats_names_them_together() -> None:
    clock = Clock()
    models = scripted(**{f"s{n}": Scripted(failed(None)) for n in range(5)})
    with pytest.raises(EndpointError) as raised:
        play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    assert str(raised.value) == (
        "model calls still failing after 15 min: seats 0, 1, 2, 3, 4 (stub):"
        " gave up after 5 attempts; last error: ConnectError: refused"
    )


class Pooled(Scripted):
    """A `Scripted` model several seats share, which fails if its pool is reset while a
    call of it runs; the machine sleeps for a minute at the end of each call numbered in
    `sleeps_on` (from 1)."""

    def __init__(self, clock: "Clock", *replies: str | Completion, sleeps_on: set[int]) -> None:
        super().__init__(*replies, delays=(0.01,))
        self.clock, self.sleeps_on = clock, sleeps_on
        self.running = 0
        self.drops = 0

    async def complete(self, messages: Messages) -> Completion:
        self.running += 1
        number = len(self.users) + 1
        try:
            reply = await super().complete(messages)
            if number in self.sleeps_on:
                self.clock.sleep(60)
            return reply
        finally:
            self.running -= 1

    async def drop_connections(self) -> None:
        assert self.running == 0, "a pool was reset while one of its calls ran"
        self.drops += 1


def test_a_shared_adapter_is_never_reset_while_one_of_its_calls_runs() -> None:
    """Seats 0 to 4 share one adapter. In the first round its first call, seat 0's,
    fails, and the machine sleeps as its third, seat 2's, ends, so it and the calls in
    flight then are made again: its pool is reset before the second try, once none of
    its calls runs."""
    clock = Clock()
    pooled = Pooled(clock, failed(503), "{}", sleeps_on={3})
    models = scripted(**{f"s{n}": pooled for n in range(5)})
    result, rec = play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    assert pooled.drops == 1 and clock.waits == [1.0]
    tried = [(len(record.failed), len(record.slept)) for n, record in rec.calls if n < 5]
    assert tried == [(1, 0), (0, 0), (0, 1), (0, 1), (0, 1)]
    assert [s["adapter_errors"] for s in result["seats"][:5]] == [1, 0, 0, 0, 0]


def test_element_errors_fed_back_next_turn() -> None:
    reply = {
        "standing_order": {"type": "move_to", "point": "Nowhere Land"},
        "actions": [
            {"type": "level_up", "ability": "r"},
            {"type": "buy", "item": "sword"},
            {"type": "buy", "item": "Boots"},
        ],
    }
    models = scripted(s0=Scripted(json.dumps(reply), "{}"))
    result, _ = play(stubs(max_game_secs=8), adapters=models)
    assert history(models[0].users[1]) == [
        (
            '0:00 {"actions": [{"type": "level_up", "ability": "R"},'
            ' {"type": "buy", "item": "boots"}]}'
            " -> level_up R: rejected, cannot_level_yet; buy boots: accepted;"
            ' standing_order: unknown landmark "Nowhere Land"; actions[1]: unknown item "sword"'
        )
    ]
    assert result["seats"][0]["model_commands_rejected"] == 1


def test_results_name_each_command_by_its_values() -> None:
    reply = {
        "standing_order": {"type": "move_to", "point": "map center"},
        "actions": [
            {"type": "place_ward", "point": [600.5, 1100]},
            {"type": "cast", "ability": "q", "unit": "#12"},
        ],
    }
    models = scripted(s0=Scripted(json.dumps(reply), "{}"))
    play(stubs(max_game_secs=8), adapters=models)
    (line,) = history(models[0].users[1])
    shown, results = line.split(" -> ")
    assert shown == (
        '0:00 {"standing_order": {"type": "move_to", "point": [6000, 6000]}, "actions":'
        ' [{"type": "place_ward", "point": [600.5, 1100], "kind": "stealth"},'
        ' {"type": "cast", "ability": "Q", "unit": 12}]}'
    )
    assert results.split("; ")[0] == "move_to 6000 6000: accepted"
    assert results.split("; ")[1].startswith("place_ward 600.5 1100 stealth: ")
    assert results.split("; ")[2].startswith("cast Q 12: rejected, ")


def test_history_holds_the_last_decisions_with_their_results() -> None:
    farm = '{"standing_order": {"type": "farm", "lane": "top"}}'
    models = scripted(s0=Scripted(push("top"), farm, "no json", "{}"))
    play(stubs(max_game_secs=20, history_decisions=2), adapters=models)
    pushed = '0:00 {"standing_order": {"type": "push", "lane": "top"}} -> push top: accepted'
    farmed = '0:04 {"standing_order": {"type": "farm", "lane": "top"}} -> farm top: accepted'
    invalid = "0:08 invalid: no JSON object found"
    assert [history(user) for user in models[0].users] == [
        [],
        [pushed],
        [pushed, farmed],
        [farmed, invalid],
        [invalid, "0:12 {}"],
    ]
    # Each decision shows once, its results on its own line.
    assert all(user.count("farm top: accepted") <= 1 for user in models[0].users)


def test_notes_persist_until_rewritten() -> None:
    replies = [
        '{"notes": "plan A"}',
        "{}",
        '{"notes": "plan B"}',
        "nonsense",
        '{"notes": ""}',
        "{}",
    ]
    models = scripted(s0=Scripted(*replies))
    play(stubs(max_game_secs=24), adapters=models)
    notes = [
        next((line for line in user.splitlines() if line.startswith("your notes:")), None)
        for user in models[0].users
    ]
    assert notes == [None, *["your notes: plan A"] * 2, *["your notes: plan B"] * 2, None]


def test_a_cut_chat_is_reported_to_its_sender() -> None:
    long = json.dumps({"chat": "x" * (MAX_CHAT_CHARS + 50)})
    models = scripted(s1=Scripted(long, "{}"), s6=Scripted(long, "{}"))
    play(stubs(max_game_secs=8, chat={"blue": True, "red": False}), adapters=models)
    kept = "x" * MAX_CHAT_CHARS
    assert history(models[1].users[1]) == [
        f'0:00 {{"chat": "{kept}"}} -> chat: cut to {MAX_CHAT_CHARS} characters'
    ]
    assert f'seat 1 blue jungle thorn: "{kept}"' in models[0].users[1].splitlines()
    # With chat off nothing is sent, so nothing was cut.
    assert history(models[6].users[1]) == [f'0:00 {{"chat": "{kept}"}}']


def test_cut_notes_are_reported() -> None:
    """Notes over the limit are kept cut, as chat is, and the model is told."""
    long = json.dumps({"notes": "n" * (MAX_NOTES_CHARS + 1)})
    models = scripted(s2=Scripted(long, "{}"))
    play(stubs(max_game_secs=8), adapters=models)
    kept = "n" * MAX_NOTES_CHARS
    assert f"your notes: {kept}" in models[2].users[1].splitlines()
    assert history(models[2].users[1]) == [
        f"0:00 {{}} -> notes: cut to {MAX_NOTES_CHARS} characters"
    ]


def ranks_by_order(order: list[str], level: int) -> list[int]:
    return [order[:level].count(slot) for slot in "QWER"]


@pytest.mark.parametrize("auto_level", [True, False])
def test_auto_level_spends_points(auto_level: bool) -> None:
    """Points a model leaves unspent go by its champion's level order, through the
    command log only: the model is not told, and they count in no reject."""
    config = parse_config(pushers(max_game_secs=240))
    config.auto_level = auto_level
    result, rec = play(config)
    catalog = Catalog(rec.game.catalog())
    levels = []
    for seat in range(10):
        me = rec.game.observe(seat)["me"]
        levels.append(me["level"])
        order = catalog.champion(catalog.seat(seat)["champion"])["level_order"]
        if auto_level:
            assert me["skill_points"] == 0
            assert me["ranks"] == ranks_by_order(order, me["level"])
        else:
            assert (me["skill_points"], me["ranks"]) == (me["level"], [0, 0, 0, 0])
    assert max(levels) >= 3
    spent = [e for e in rec.entries if e["source"] == "auto_level"]
    assert len(spent) == (sum(levels) if auto_level else 0)
    assert all(e["result"] is None and e["command"]["type"] == "level_up" for e in spent)
    assert all(seat["model_commands_rejected"] == 0 for seat in result["seats"])
    assert not any("level_up" in record.user_message for _, record in rec.calls)
    issued = [entry["command"]["type"] for _, record in rec.calls for entry in record.issued]
    assert set(issued) == {"push"}


def test_auto_level_takes_what_the_model_left() -> None:
    """A model that ranks W first leaves the level order's first entry, Q, for the next
    point."""
    level_w = '{"actions": [{"type": "level_up", "ability": "W"}]}'
    models = scripted(s0=Scripted(level_w, push("top")))
    _, rec = play(parse_config(pushers(max_game_secs=240)), adapters=models)
    me = rec.game.observe(0)["me"]
    assert me["skill_points"] == 0 and sum(me["ranks"]) == me["level"] >= 2
    spent = [
        e["command"]["ability"]
        for e in rec.entries
        if (e["seat"], e["source"]) == (0, "auto_level")
    ]
    assert spent[:1] == ["Q"] and len(spent) == me["level"] - 1


def test_bot_and_llm_seats_mix(provider: "Provider", monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("MOBA_TEST_KEY", "sk-test")
    usage = {
        "prompt_tokens": 1000,
        "completion_tokens": 100,
        "completion_tokens_details": {"reasoning_tokens": 40},
    }
    provider.reply = lambda body: (200, {**answer(push("mid")), "usage": usage}, 0.0)
    config = parse_config(f"""
        seed = 3
        max_game_secs = 8
        [teams.blue]
        kind = "llm"
        base_url = "{provider.base_url}"
        model = "push-model"
        api_key_env = "MOBA_TEST_KEY"
        temperature = 0.5
        max_tokens = 300
        extra = {{ seed = 1 }}
        input_price_per_mtok = 2.0
        output_price_per_mtok = 8.0
        [teams.blue.roles.support]
        kind = "bot"
        [teams.red]
        kind = "bot"
    """)
    result, rec = play(config)
    probe, *calls = provider.requests
    # The preflight sends the request seat 0 makes in the first round, settings and all.
    assert probe["body"] == calls[[seat_called(c) for c in calls].index(0)]["body"]
    assert probe["body"]["messages"][1]["content"] == rec.calls[0][1].user_message
    assert len(calls) == 8
    assert {request["auth"] for request in provider.requests} == {"Bearer sk-test"}
    assert all(
        (c["body"]["temperature"], c["body"]["max_tokens"], c["body"]["seed"]) == (0.5, 300, 1)
        for c in calls
    )
    assert sorted(map(seat_called, calls)) == [0, 0, 1, 1, 2, 2, 3, 3]
    seats = result["seats"]
    assert [(s["kind"], s["label"]) for s in seats] == [("llm", "push-model")] * 4 + [
        ("bot", "bot")
    ] * 6
    for seat in seats[:4]:
        assert seat["decisions"] == 2
        assert (seat["prompt_tokens"], seat["completion_tokens"], seat["reasoning_tokens"]) == (
            2000,
            200,
            80,
        )
        assert seat["cost_usd"] == pytest.approx((2000 * 2.0 + 200 * 8.0) / 1e6)
    for seat in seats[4:]:
        assert seat["decisions"] == 0 and seat["commands_issued"] > 0
        assert all(seat[k] is None for k in ("invalid_decision_rate", "cost_usd", "latency_s_p95"))
    sources = {(e["seat"] >= 4, e["source"]) for e in rec.entries}
    assert sources == {(False, "agent"), (False, "auto_level"), (True, "bot")}


def seat_called(request: dict[str, Any]) -> int:
    """The seat whose system prompt a request sends: `You are seat 3 in a 5v5 ...`."""
    return int(request["body"]["messages"][0]["content"].split()[3])


def test_llm_timeouts_counted_end_to_end(
    provider: "Provider", monkeypatch: pytest.MonkeyPatch
) -> None:
    """A server slower than `timeout_s` times every call out; the match goes on."""
    provider.reply = lambda body: (200, answer("{}"), SLOW_SERVER_S)
    config = parse_config(f"""
        seed = 3
        max_game_secs = 8
        [teams.blue]
        kind = "llm"
        base_url = "{provider.base_url}"
        model = "slow"
        max_tokens = 300
        timeout_s = 0.2
        retries = 0
        [teams.red]
        kind = "bot"
    """)
    started = time.perf_counter()
    result, rec = play(config, preflight=False)
    # The two rounds take about 0.4 s, and calls not cut at timeout_s would take a minute:
    # the bound sits far from both, beyond what a loaded runner adds.
    assert time.perf_counter() - started < SLOW_SERVER_S / 2
    assert [s["timeouts"] for s in result["seats"]] == [2] * 5 + [0] * 5
    assert all(0.2 <= record.completion.latency_s < SLOW_SERVER_S / 2 for _, record in rec.calls)
    # Latency is of the replies, and there were none.
    assert all(s["latency_s_mean"] is None for s in result["seats"][:5])


# How long the slow server takes to answer, far beyond the timeout it is called with.
SLOW_SERVER_S = 30.0


class Clock:
    """A wall clock and a steady one that run together until `sleep`, which moves the wall
    clock alone, as a system sleep moves `time.time` and not `time.monotonic`. Its waits,
    kept in `waits`, move both clocks and take no time."""

    def __init__(self) -> None:
        self.slept = 0.0
        self.waited = 0.0
        self.waits: list[float] = []

    def wall(self) -> float:
        return time.monotonic() + self.waited + self.slept

    def steady(self) -> float:
        return time.monotonic() + self.waited

    def sleep(self, secs: float) -> None:
        self.slept += secs

    async def wait(self, secs: float) -> None:
        self.waits.append(secs)
        self.waited += secs
        await asyncio.sleep(0)

    @property
    def clocks(self) -> Clocks:
        return Clocks(wall=self.wall, steady=self.steady, sleep=self.wait)


class Interrupting(Clock):
    """A `Clock` whose first wait is cut short, as Ctrl-C or SIGTERM cancels the match."""

    async def wait(self, secs: float) -> None:
        task = asyncio.current_task()
        assert task is not None
        task.cancel()
        await super().wait(secs)


class Sleepy(Scripted):
    """A `Scripted` model that waits 10 ms a call, so the other seats' calls with no delay
    are done by then, and at the end of each call numbered in `sleeps_on` (from 1) puts
    the machine to sleep for `secs` on `clock`."""

    def __init__(
        self, clock: Clock, *replies: str | Completion, sleeps_on: set[int], secs: float = 60
    ) -> None:
        super().__init__(*replies, delays=(0.01,))
        self.clock, self.sleeps_on, self.secs = clock, sleeps_on, secs

    async def complete(self, messages: Messages) -> Completion:
        completion = await super().complete(messages)
        if len(self.users) in self.sleeps_on:
            self.clock.sleep(self.secs)
        return completion


TIMED_OUT = completion(None, error="timed out after 120 s", timed_out=True, latency_s=120.0)


def test_a_call_the_machine_slept_during_is_made_again() -> None:
    """Seat 3's first call, the last of its round in flight, times out across a 60 s
    sleep: it is made again with the same messages, only the second attempt counts, and
    the match is the one played awake."""
    clock = Clock()
    models = scripted(s3=Sleepy(clock, TIMED_OUT, push("bot"), sleeps_on={1}))
    result, rec = play(stubs(), adapters=models, clocks=clock.clocks)
    awake, _ = play(stubs(), adapters=scripted(s3=Scripted(push("bot"))))
    assert result == awake
    seat = result["seats"][3]
    assert (seat["decisions"], seat["timeouts"], seat["adapter_errors"]) == (15, 0, 0)
    assert (seat["invalid_decisions"], seat["latency_s_mean"]) == (0, 0.0)
    assert len(models[3].users) == 16 and models[3].users[0] == models[3].users[1]
    records = [record for n, record in rec.calls if n == 3]
    assert [len(record.slept) for record in records] == [1] + [0] * 14
    assert records[0].slept == [TIMED_OUT]
    assert records[0].completion.text == push("bot")
    # The other seats are untouched.
    assert all(len(models[n].users) == 15 for n in range(10) if n != 3)
    assert all(record.slept == [] for n, record in rec.calls if n != 3)


def test_every_call_in_flight_across_a_sleep_is_made_again() -> None:
    clock = Clock()
    models = {n: Scripted(delays=(0.05,)) for n in range(10)}
    models[3] = Sleepy(clock, sleeps_on={1})
    _, rec = play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    assert [len(record.slept) for _, record in rec.calls] == [1] * 10
    assert [len(model.users) for model in models.values()] == [2] * 10


def test_a_reply_that_came_across_a_sleep_is_asked_for_again() -> None:
    """The game waits for the round, so a reply that came across a sleep would decide on
    the same state; it is still asked for again, as its call was not timed awake."""
    clock = Clock()
    models = scripted(s3=Sleepy(clock, push("top"), push("bot"), sleeps_on={1}))
    _, rec = play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    (record,) = [record for n, record in rec.calls if n == 3]
    assert (record.completion.text, len(record.slept)) == (push("bot"), 1)
    assert rec.game.observe(3)["me"]["order"] == {"type": "push", "lane": "bot"}


def test_a_call_is_made_again_at_most_max_sleep_redos_times() -> None:
    clock = Clock()
    models = scripted(s3=Sleepy(clock, TIMED_OUT, sleeps_on=set(range(1, 10))))
    result, rec = play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    assert len(models[3].users) == 1 + MAX_SLEEP_REDOS
    (record,) = [record for n, record in rec.calls if n == 3]
    assert record.slept == [TIMED_OUT] * MAX_SLEEP_REDOS
    assert result["seats"][3]["timeouts"] == 1


def test_a_wall_clock_step_under_the_sleep_gap_is_not_a_sleep() -> None:
    """An NTP step or slew moves the wall clock by far less than `SLEEP_GAP_S`."""
    clock = Clock()
    models = scripted(s3=Sleepy(clock, TIMED_OUT, sleeps_on={1}, secs=SLEEP_GAP_S - 1))
    result, rec = play(stubs(max_game_secs=4), adapters=models, clocks=clock.clocks)
    assert len(models[3].users) == 1
    assert result["seats"][3]["timeouts"] == 1
    assert all(record.slept == [] for _, record in rec.calls)


def test_the_transcript_counts_a_call_made_again(tmp_path: Path) -> None:
    clock = Clock()
    models = scripted(s3=Sleepy(clock, TIMED_OUT, push("bot"), sleeps_on={1}))
    recorder = FileRecorder(tmp_path / "out")
    asyncio.run(
        run_match(stubs(max_game_secs=8), recorder=recorder, adapters=models, clocks=clock.clocks)
    )
    for n in range(10):
        calls = (tmp_path / "out" / "transcripts" / f"seat-{n}.jsonl").read_text().splitlines()
        slept = [json.loads(call)["slept_attempts"] for call in calls]
        assert slept == ([[SLEPT_LINE], []] if n == 3 else [[], []])


# What a transcript line says of `TIMED_OUT`, dropped for a sleep.
SLEPT_LINE = {
    "provider": None,
    "model": None,
    "usage": {
        "prompt_tokens": None,
        "cached_tokens": None,
        "completion_tokens": None,
        "reasoning_tokens": None,
    },
    "latency_s": 120.0,
    "attempts": 1,
    "error": "timed out after 120 s",
    "timed_out": True,
}


def test_the_tokens_of_an_attempt_dropped_for_a_sleep_are_counted() -> None:
    """They were spent, so the seat's tokens and cost count every attempt; its latency,
    timeouts, and decision come from the last."""
    clock = Clock()
    slept = completion(push("top"), prompt_tokens=1000, completion_tokens=300, latency_s=40.0)
    last = completion(push("bot"), prompt_tokens=1000, completion_tokens=100, latency_s=2.0)
    models = scripted(s3=Sleepy(clock, slept, last, sleeps_on={1}))
    config = stubs(max_game_secs=4)
    priced = dataclasses.replace(
        config.seats[3], input_price_per_mtok=1.0, output_price_per_mtok=10.0
    )
    config = dataclasses.replace(config, seats=[*config.seats[:3], priced, *config.seats[4:]])
    result, rec = play(config, adapters=models, clocks=clock.clocks)
    seat = result["seats"][3]
    assert (seat["prompt_tokens"], seat["completion_tokens"]) == (2000, 400)
    assert seat["cost_usd"] == pytest.approx((2000 * 1.0 + 400 * 10.0) / 1e6)
    assert (seat["decisions"], seat["timeouts"], seat["latency_s_mean"]) == (1, 0, 2.0)
    ((_, record),) = [(n, record) for n, record in rec.calls if n == 3]
    assert (record.completion, record.slept) == (last, [slept])
    assert rec.game.observe(3)["me"]["order"] == {"type": "push", "lane": "bot"}


class Pool(httpx.AsyncBaseTransport):
    """A transport that sends each request on its open connection, opening one when it
    has none, as a pool reuses its idle one, until it is closed. A connection open when
    `clock` sleeps dies, as one a NAT drops while the machine sleeps: a request on it
    never gets an answer. The machine sleeps for 60 s during the requests numbered in
    `sleeps_on` (from 1)."""

    def __init__(self, clock: Clock, sleeps_on: frozenset[int] = frozenset()) -> None:
        self.clock, self.sleeps_on = clock, sleeps_on
        # The open connection's number, and how long the machine had slept as it opened.
        self.connection: tuple[int, float] | None = None
        self.used: list[int] = []

    async def handle_async_request(self, request: httpx.Request) -> httpx.Response:
        if self.connection is None:
            self.connection = (len(set(self.used)) + 1, self.clock.slept)
        number, slept = self.connection
        self.used.append(number)
        if len(self.used) in self.sleeps_on:
            self.clock.sleep(60)
        if self.clock.slept != slept:
            await asyncio.Event().wait()
        return httpx.Response(200, json={"choices": [{"message": {"content": push("mid")}}]})

    async def aclose(self) -> None:
        self.connection = None


class SleepsAfterRound(Recording):
    """A recorder during whose first round's end the machine sleeps for 60 s on `clock`,
    once every call of the round has ended."""

    def __init__(self, clock: Clock) -> None:
        super().__init__()
        self.clock = clock

    def call(self, seat: int, record: CallRecord) -> None:
        super().call(seat, record)
        if len(self.calls) == 1:
            self.clock.sleep(60)


@pytest.mark.parametrize(
    ("sleep", "used"),
    [("none", [1, 1]), ("during a call", [1, 2, 2]), ("between calls", [1, 2])],
)
def test_after_a_sleep_an_adapter_calls_on_new_connections(sleep: str, used: list[int]) -> None:
    """A pooled connection the machine slept with looks fresh to its pool, which times it
    on `time.monotonic`, but may be dead; the next call opens a new one instead, both when
    the sleep came during a call, which is then made again, and when it came after the
    adapter's last call ended."""
    clock = Clock()
    pool = Pool(clock, frozenset({1}) if sleep == "during a call" else frozenset())
    model = OpenAICompatibleAdapter(
        base_url="https://api.example/v1",
        model="m",
        api_key_env=None,
        timeout_s=0.3,
        retries=0,
        transport=pool,
    )
    recorder = SleepsAfterRound(clock) if sleep == "between calls" else Recording()
    run = run_match(
        stubs(max_game_secs=8), recorder=recorder, adapters={0: model}, clocks=clock.clocks
    )
    result = asyncio.run(run)
    assert pool.used == used
    seat = result["seats"][0]
    assert (seat["decisions"], seat["timeouts"], seat["adapter_errors"]) == (2, 0, 0)


class Overlapping(Scripted):
    """A `Scripted` model that counts, in `running`, the calls of all its kind in flight
    at once, and keeps the most in `peak`."""

    running = 0
    peak = 0

    async def complete(self, messages: Messages) -> Completion:
        Overlapping.running += 1
        Overlapping.peak = max(Overlapping.peak, Overlapping.running)
        try:
            return await super().complete(messages)
        finally:
            Overlapping.running -= 1


def test_adapters_called_concurrently(monkeypatch: pytest.MonkeyPatch) -> None:
    """Every call of a round is in flight before any ends: counted rather than timed, so
    a loaded runner cannot fail it."""
    monkeypatch.setattr(Overlapping, "peak", 0)
    models = {n: Overlapping(delays=(0.01,)) for n in range(10)}
    result, _ = play(stubs(max_game_secs=4), adapters=models)
    assert Overlapping.peak == 10
    assert [s["decisions"] for s in result["seats"]] == [1] * 10


def llm_config(
    provider: "Provider", *, model: str = "m", key: str = "MOBA_TEST_KEY"
) -> MatchConfig:
    return parse_config(f"""
        seed = 1
        max_game_secs = 8
        [teams.blue]
        kind = "llm"
        base_url = "{provider.base_url}"
        model = "{model}"
        api_key_env = "{key}"
        retries = 0
        [teams.red]
        kind = "bot"
    """)


def test_preflight_failure_aborts_before_start(
    provider: "Provider", monkeypatch: pytest.MonkeyPatch
) -> None:
    rec = Recording()
    monkeypatch.delenv("MOBA_TEST_UNSET_KEY", raising=False)
    config = llm_config(provider, key="MOBA_TEST_UNSET_KEY")
    with pytest.raises(PreflightError) as raised:
        asyncio.run(run_match(config, recorder=rec))
    assert str(raised.value) == (
        'seats 0, 1, 2, 3, 4: api key env var "MOBA_TEST_UNSET_KEY" is not set'
    )
    assert provider.requests == []
    # A wrong model id: the endpoint answers 404 to the one request.
    monkeypatch.setenv("MOBA_TEST_KEY", "sk-test")
    provider.reply = lambda body: (404, {"error": f"no model {body['model']}"}, 0.0)
    with pytest.raises(PreflightError) as raised:
        asyncio.run(run_match(llm_config(provider, model="no-such-model"), recorder=rec))
    assert str(raised.value).startswith(
        f"preflight failed: seats 0, 1, 2, 3, 4 (no-such-model at {provider.base_url}): HTTP 404"
    )
    assert "sk-test" not in str(raised.value)
    assert len(provider.requests) == 1
    assert rec.log == []


REFUSED = {"error": {"message": "Unsupported parameter: reasoning_effort"}}


def refuses_reasoning_effort(body: dict[str, Any]) -> tuple[int, dict[str, Any], float]:
    """A provider that refuses a parameter it does not support, as the reviewer's did."""
    return (400, REFUSED, 0.0) if "reasoning_effort" in body else (200, answer(push("mid")), 0.0)


def reasoning_config(provider: "Provider") -> MatchConfig:
    return parse_config(f"""
        seed = 1
        max_game_secs = 180
        [teams.blue]
        kind = "llm"
        base_url = "{provider.base_url}"
        model = "m"
        max_tokens = 300
        extra = {{ reasoning_effort = "high" }}
        [teams.red]
        kind = "bot"
    """)


def test_an_endpoint_refusing_a_parameter_fails_the_preflight(provider: "Provider") -> None:
    """The preflight sends the seat's real request, extra parameters and all, so a
    parameter the endpoint refuses stops the match before it starts."""
    provider.reply = refuses_reasoning_effort
    rec = Recording()
    with pytest.raises(PreflightError) as raised:
        asyncio.run(run_match(reasoning_config(provider), recorder=rec))
    assert str(raised.value) == (
        f"preflight failed: seats 0, 1, 2, 3, 4 (m at {provider.base_url}):"
        f" HTTP 400: {json.dumps(REFUSED)}"
    )
    assert len(provider.requests) == 1 and rec.log == []
    (probe,) = provider.requests
    assert (probe["body"]["reasoning_effort"], probe["body"]["max_tokens"]) == ("high", 300)


@pytest.mark.parametrize(
    ("finish", "why"),
    [
        ({}, "the reply has no text"),
        ({"finish_reason": "length"}, "the reply has no text; it was cut at the output token cap"),
    ],
    ids=["empty", "cut"],
)
def test_an_endpoint_that_replies_with_no_text_fails_the_preflight(
    provider: "Provider", monkeypatch: pytest.MonkeyPatch, finish: dict[str, str], why: str
) -> None:
    """A reply with no text would make every decision invalid; one cut at the output cap
    says so, as a reasoning model whose `max_tokens` is too low for its thinking does."""
    monkeypatch.setenv("MOBA_TEST_KEY", "sk-test")
    reply = {"choices": [{"message": {"content": None, "reasoning_content": "hmm"}, **finish}]}
    provider.reply = lambda body: (200, reply, 0.0)
    with pytest.raises(PreflightError) as raised:
        asyncio.run(run_match(llm_config(provider), recorder=Recording()))
    assert str(raised.value) == (
        f"preflight failed: seats 0, 1, 2, 3, 4 (m at {provider.base_url}): {why}"
    )


def test_a_refused_call_aborts_the_match_at_once(provider: "Provider") -> None:
    """Without the preflight, the same refusal comes in the first round: making the call
    again cannot help, so the match is aborted, and its result says why."""
    provider.reply = refuses_reasoning_effort
    rec = Recording()
    with pytest.raises(EndpointError) as raised:
        asyncio.run(run_match(reasoning_config(provider), recorder=rec, preflight=False))
    message = (
        f"model calls refused: seats 0, 1, 2, 3, 4 (m at {provider.base_url}):"
        f" HTTP 400: {json.dumps(REFUSED)}"
    )
    assert str(raised.value) == message
    assert len(provider.requests) == 5 and rec.calls == []
    assert rec.aborted is not None
    reason, result = rec.aborted
    assert reason == f"EndpointError: {message}"
    assert (result["end_reason"], result["abort_reason"], result["winner"]) == (
        "aborted",
        reason,
        None,
    )
    assert result["duration_secs"] == 0.0


def test_credits_running_out_mid_match_abort_it(
    provider: "Provider", monkeypatch: pytest.MonkeyPatch
) -> None:
    """An HTTP 402 in the second round, its body quoting the key: the match is aborted
    there, and its reason names the endpoint but never the key."""
    monkeypatch.setenv("MOBA_TEST_KEY", "sk-test")
    calls = itertools.count()

    def reply(body: dict[str, Any]) -> tuple[int, dict[str, Any], float]:
        if next(calls) < 5:
            return 200, answer(push("mid")), 0.0
        return 402, {"error": "key sk-test has no credits left"}, 0.0

    provider.reply = reply
    rec = Recording()
    with pytest.raises(EndpointError):
        asyncio.run(run_match(llm_config(provider), recorder=rec, preflight=False))
    assert len(provider.requests) == 10
    assert rec.aborted is not None
    reason, result = rec.aborted
    assert reason == (
        f"EndpointError: model calls refused: seats 0, 1, 2, 3, 4 (m at {provider.base_url}):"
        ' HTTP 402: {"error": "key [redacted] has no credits left"}'
    )
    assert "sk-test" not in json.dumps(result)
    assert (result["duration_secs"], [s["decisions"] for s in result["seats"][:5]]) == (
        4.0,
        [1] * 5,
    )


def test_preflight_skips_seats_with_given_adapters(
    provider: "Provider", monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.delenv("MOBA_TEST_UNSET_KEY", raising=False)
    config = llm_config(provider, key="MOBA_TEST_UNSET_KEY")
    result, _ = play(config, adapters={n: Scripted() for n in range(5)})
    assert provider.requests == [] and result["end_reason"] == "time_cap"
    # Without preflight, the missing key is still found before the match starts.
    rec = Recording()
    with pytest.raises(ConfigError, match=r'^seat 0: api key env var "MOBA_TEST_UNSET_KEY"'):
        asyncio.run(run_match(config, recorder=rec, preflight=False))
    assert rec.log == []


def test_stub_match_is_deterministic() -> None:
    """Two runs of one config end alike, whatever order the calls finish in."""
    config = parse_config(pushers())
    chat = '{"chat": "on my way", "actions": [{"type": "buy", "item": "boots"}]}'
    runs = []
    for delays in ([0.002 * n for n in range(10)], [0.002 * (9 - n) for n in range(10)]):
        models = {
            n: Scripted(chat, push(LANES[ROLES[n % 5]]), delays=(delays[n],)) for n in range(10)
        }
        result, rec = play(config, adapters=models)
        assert rec.snaps[-1]["hash"] == rec.game.state_hash()
        runs.append((rec.snaps[-1]["hash"], [r.user_message for _, r in rec.calls], rec.entries))
        runs[-1] += (result,)
    assert runs[0] == runs[1]


def test_recorder_gets_every_step_in_order() -> None:
    _, rec = play(parse_config(pushers()))
    names = [name for name, _ in rec.log]
    assert names[:2] == ["start", "snapshot"] and names[2:12] == ["call"] * 10
    assert names[-1] == "finish" and "abort" not in names
    assert [snap["tick"] for snap in rec.snaps] == list(range(0, 1201, 10))
    # Each step's commands were issued since the snapshot before them.
    assert handed_over_in_order(rec)
    assert len(rec.entries) == sum(stats["commands_issued"] for stats in rec.game.seat_stats())
    assert rec.game.drain_command_log() == []
    assert rec.event_list == rec.game.events(0)
    assert rec.event_list[-1]["event"]["type"] == "game_over"
    assert rec.snaps[-1]["hash"] == rec.game.state_hash()


def handed_over_in_order(rec: Recording) -> bool:
    """Whether each command and event came after the snapshot before it, within 10 ticks."""
    last = 0
    for name, detail in rec.log:
        if name == "snapshot":
            last = detail
        elif name in ("commands", "events") and not all(last <= t < last + 10 for t in detail):
            return False
    return True


class EndsAt:
    """An engine whose game ends, Blue winning, at tick `end`."""

    end = 105

    def __init__(self, *args: Any, **kwargs: Any) -> None:
        self.engine = Engine(*args, **kwargs)

    def __getattr__(self, name: str) -> Any:
        return getattr(self.engine, name)

    @property
    def outcome(self) -> dict[str, Any] | None:
        if self.engine.tick < self.end:
            return None
        return {"winner": "blue", "reason": "core_destroyed", "tick": self.end}

    def advance(self, ticks: int) -> int:
        return self.engine.advance(min(ticks, self.end - self.engine.tick))


def test_snapshots_stay_on_the_ten_tick_grid(monkeypatch: pytest.MonkeyPatch) -> None:
    """Rounds 45 ticks apart still snapshot every 10 ticks, and once more at a game end
    off that grid."""
    config = parse_config("decision_interval = 2.25\n" + pushers(max_game_secs=6))
    _, rec = play(config)
    assert sorted({record.tick for _, record in rec.calls}) == [0, 45, 90]
    assert [snap["tick"] for snap in rec.snaps] == list(range(0, 121, 10))
    assert {entry["tick"] for entry in rec.entries if entry["source"] == "agent"} == {0, 45, 90}
    assert handed_over_in_order(rec)
    monkeypatch.setattr("moba_env.llm.runner.Engine", EndsAt)
    result, rec = play(config)
    assert [snap["tick"] for snap in rec.snaps] == [*range(0, 101, 10), 105]
    assert (result["end_reason"], result["winner"]) == ("core_destroyed", "blue")
    assert handed_over_in_order(rec)


def two_adapters(provider: "Provider") -> MatchConfig:
    """Blue llm seats that need two adapters (seats 0 to 3 share one), Red stubs."""
    return parse_config(f"""
        seed = 1
        max_game_secs = 8
        [teams.blue]
        kind = "llm"
        base_url = "{provider.base_url}"
        model = "m"
        [teams.blue.roles.support]
        max_tokens = 50
        [teams.red]
        kind = "stub"
        response = "{{}}"
    """)


def test_built_adapters_are_closed_and_given_ones_are_not(
    provider: "Provider", monkeypatch: pytest.MonkeyPatch
) -> None:
    closed: list[OpenAICompatibleAdapter] = []
    aclose = OpenAICompatibleAdapter.aclose

    async def closing(self: OpenAICompatibleAdapter) -> None:
        closed.append(self)
        await aclose(self)

    monkeypatch.setattr(OpenAICompatibleAdapter, "aclose", closing)
    config = two_adapters(provider)
    given = Scripted()
    play(config, adapters={5: given}, preflight=False)
    # Seats 0 to 3 share one adapter; seat 4 has its own.
    assert len(closed) == 2 and len(set(map(id, closed))) == 2
    assert not given.closed
    with pytest.raises(RuntimeError, match="boom"):
        play(config, adapters={5: Scripted(fail_on=2)}, preflight=False)
    assert len(closed) == 4


@pytest.fixture
def failing_close(monkeypatch: pytest.MonkeyPatch) -> list[OpenAICompatibleAdapter]:
    """Makes the first `OpenAICompatibleAdapter.aclose`, and every other one after it,
    raise once the adapter is closed; gives the list of adapters closed."""
    closed: list[OpenAICompatibleAdapter] = []
    aclose = OpenAICompatibleAdapter.aclose

    async def failing(self: OpenAICompatibleAdapter) -> None:
        closed.append(self)
        await aclose(self)
        if len(closed) % 2 == 1:
            raise OSError("socket gone")

    monkeypatch.setattr(OpenAICompatibleAdapter, "aclose", failing)
    return closed


def test_every_built_adapter_is_closed_when_one_fails_to(
    provider: "Provider", failing_close: list[OpenAICompatibleAdapter]
) -> None:
    """After a match that ended well the first close failure is raised; after one that
    did not, the match's own exception goes on, the close failure noted on it."""
    rec = Recording()
    config = two_adapters(provider)
    with pytest.raises(OSError, match="socket gone"):
        asyncio.run(run_match(config, recorder=rec, adapters={5: Scripted()}, preflight=False))
    assert len(failing_close) == 2
    assert rec.result is not None and rec.aborted is None
    with pytest.raises(RuntimeError, match="boom") as raised:
        play(config, adapters={5: Scripted(fail_on=2)}, preflight=False)
    assert len(failing_close) == 4
    assert raised.value.__notes__ == ["closing an adapter failed too: OSError('socket gone')"]


def test_every_preflight_probe_is_closed_when_one_fails_to(
    provider: "Provider", failing_close: list[OpenAICompatibleAdapter]
) -> None:
    config = parse_config(f"""
        seed = 1
        max_game_secs = 8
        [teams.blue]
        kind = "llm"
        base_url = "{provider.base_url}"
        model = "m"
        retries = 0
        [teams.red]
        kind = "llm"
        base_url = "{provider.base_url}"
        model = "n"
        retries = 0
    """)
    rec = Recording()
    with pytest.raises(OSError, match="socket gone"):
        asyncio.run(run_match(config, recorder=rec))
    assert len(failing_close) == 2 and rec.log == []
    provider.reply = lambda body: (404, {}, 0.0) if body["model"] == "n" else (200, answer("{}"), 0)
    with pytest.raises(PreflightError, match=r"^preflight failed: seats 5, .* HTTP 404") as raised:
        asyncio.run(run_match(config, recorder=rec))
    assert len(failing_close) == 4 and rec.log == []
    assert raised.value.__notes__ == ["closing an adapter failed too: OSError('socket gone')"]


def test_exception_mid_round_aborts_and_goes_on() -> None:
    models = scripted(s2=Scripted(fail_on=3), s7=Scripted(delays=(0.0, 0.0, 3600.0)))
    rec = Recording()
    with pytest.raises(RuntimeError, match="boom"):
        asyncio.run(run_match(stubs(), recorder=rec, adapters=models))
    assert rec.aborted is not None
    reason, result = rec.aborted
    assert reason == "RuntimeError: boom"
    assert (result["end_reason"], result["winner"], result["duration_secs"]) == (
        "aborted",
        None,
        8.0,
    )
    assert set(result) == RESULT_KEYS and all(set(s) == SEAT_KEYS for s in result["seats"])
    assert [s["decisions"] for s in result["seats"]] == [2] * 10
    assert models[7].cancelled
    assert ("finish", None) not in rec.log


def test_cancellation_aborts() -> None:
    models = {n: Scripted(delays=(0.0, 3600.0)) for n in range(10)}
    rec = Recording()

    async def go() -> None:
        task = asyncio.create_task(run_match(stubs(), recorder=rec, adapters=models))
        while len(models[9].users) < 2:
            await asyncio.sleep(0.01)
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task

    asyncio.run(go())
    assert rec.aborted is not None and rec.aborted[0] == "CancelledError"
    assert rec.aborted[1]["end_reason"] == "aborted"
    assert all(model.cancelled for model in models.values())


class Raising(Recording):
    """A recording whose method `where` raises `error` at its first call from tick `at`."""

    def __init__(self, where: str, error: BaseException, at: int = 40) -> None:
        super().__init__()
        self.where = where
        self.error = error
        self.at = at

    def _maybe(self, name: str, tick: int) -> None:
        if name == self.where and tick >= self.at:
            self.where = ""
            raise self.error

    def start(self, config: MatchConfig, catalog: Catalog, engine: Engine) -> None:
        super().start(config, catalog, engine)
        self._maybe("start", self.at)

    def commands(self, entries: list[dict[str, Any]]) -> None:
        super().commands(entries)
        self._maybe("commands", self.game.tick)

    def snapshot(self, snap: dict[str, Any]) -> None:
        super().snapshot(snap)
        self._maybe("snapshot", snap["tick"])

    def call(self, seat: int, record: CallRecord) -> None:
        super().call(seat, record)
        self._maybe("call", record.tick)

    def finish(self, result: dict[str, Any]) -> None:
        super().finish(result)
        self._maybe("finish", self.game.tick)


@pytest.mark.parametrize("where", ["start", "commands", "snapshot", "call", "finish"])
@pytest.mark.parametrize("error", [RuntimeError("disk full"), KeyboardInterrupt()])
def test_any_failure_after_start_aborts(where: str, error: BaseException) -> None:
    """Mid-advance (`commands`, `snapshot`), mid-issue (`call`), or in `finish`, the
    recorder gets an aborted result and the exception goes on."""
    rec = Raising(where, error)
    with pytest.raises(type(error)):
        asyncio.run(run_match(parse_config(pushers()), recorder=rec))
    assert rec.aborted is not None
    reason, result = rec.aborted
    assert reason == (
        "RuntimeError: disk full" if isinstance(error, RuntimeError) else "KeyboardInterrupt"
    )
    assert result["end_reason"] == "aborted" and result["winner"] is None
    assert [name for name, _ in rec.log].count("abort") == 1


def test_a_failure_after_the_game_ends_still_aborts() -> None:
    """The last snapshot comes after the game is over; a failure there aborts the match
    all the same, without its outcome."""
    rec = Raising("snapshot", RuntimeError("disk full"), at=1200)
    with pytest.raises(RuntimeError):
        asyncio.run(run_match(parse_config(pushers()), recorder=rec))
    assert rec.game.outcome is not None
    assert rec.aborted is not None
    assert (rec.aborted[1]["end_reason"], rec.aborted[1]["winner"]) == ("aborted", None)


def test_an_adapter_for_a_bot_seat_is_a_config_error() -> None:
    config = parse_config(pushers(red="bot"))
    with pytest.raises(ConfigError, match="^adapters: seat 5 is not one a model plays"):
        asyncio.run(run_match(config, adapters={5: Scripted()}))


def answer(content: str) -> dict[str, Any]:
    return {"choices": [{"message": {"role": "assistant", "content": content}}]}


class Provider:
    """A local OpenAI-compatible server. `reply(body)` gives each request's status, JSON
    body, and delay in seconds; `requests` keeps each request's path, Authorization
    header, and body."""

    def __init__(self) -> None:
        self.requests: list[dict[str, Any]] = []
        self.reply: Callable[[dict[str, Any]], tuple[int, dict[str, Any], float]] = lambda _: (
            200,
            answer("{}"),
            0.0,
        )
        provider = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self) -> None:
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                auth = self.headers.get("Authorization")
                provider.requests.append({"path": self.path, "auth": auth, "body": body})
                status, payload, delay = provider.reply(body)
                time.sleep(delay)
                data = json.dumps(payload).encode()
                try:
                    self.send_response(status)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                except OSError:
                    pass  # The client gave up first.

            def log_message(self, format: str, *args: Any) -> None:
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.base_url = f"http://127.0.0.1:{self.server.server_port}/v1"
        serve = threading.Thread(
            target=self.server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True
        )
        serve.start()

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


@pytest.fixture
def provider() -> Iterator[Provider]:
    server = Provider()
    yield server
    server.close()
