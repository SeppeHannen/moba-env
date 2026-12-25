"""Match outputs: the files `FileRecorder` writes as a match is played, and
`verify_replay` playing a replay again."""

import asyncio
import dataclasses
import json
import math
import re
import tomllib
from collections.abc import Callable
from pathlib import Path
from typing import Any

import httpx
import pytest

from moba_env import HARNESS_VERSION, Engine, __version__
from moba_env.llm import runner
from moba_env.llm.adapter import Completion, Messages, OpenAICompatibleAdapter, StubAdapter
from moba_env.llm.config import parse_config
from moba_env.llm.errors import EndpointError
from moba_env.llm.players import Clocks
from moba_env.llm.record import FileRecorder
from moba_env.llm.runner import CallRecord, run_match
from moba_env.replay import SNAPSHOT_TICKS, VerifyReport, verify_replay

# What each Blue stub seat replies, by role; Red is bots.
REPLIES: dict[str, dict[str, Any]] = {
    "top": {
        "standing_order": {"type": "push", "lane": "top"},
        "actions": [{"type": "buy", "item": "boots"}],
    },
    "jungle": {"standing_order": {"type": "clear_camp", "camp": "blue haste camp"}},
    "mid": {"standing_order": {"type": "move_to", "point": [5000.5, 5000.25]}, "chat": "mid"},
    "bot": {"standing_order": {"type": "attack_move", "point": [9000, 3000]}},
    "support": {"standing_order": {"type": "follow", "ally": 3}},
}
SPEC_RESULT_KEYS = {"winner", "end_reason", "duration_secs", "seats"}
# Spec 8's per-seat stats.
SPEC_SEAT_KEYS = {
    "kills",
    "deaths",
    "assists",
    "minion_kills",
    "gold_earned",
    "damage_to_champions",
    "objectives",
    "invalid_decision_rate",
    "timeouts",
    "prompt_tokens",
    "completion_tokens",
    "reasoning_tokens",
    "cost_usd",
}
TEAMS = ("blue", "red")
TRANSCRIPT_KEYS = {
    "tick",
    "game_secs",
    "user_message",
    "text",
    "reasoning",
    "provider",
    "model",
    "usage",
    "latency_s",
    "attempts",
    "slept_attempts",
    "failed_attempts",
    "finish_reason",
    "error",
    "timed_out",
    "decision",
    "issued",
}


def mixed(max_game_secs: int = 60, replies: dict[str, dict[str, Any]] = REPLIES) -> str:
    """A config with Blue's stub seats playing `replies` and Red's seats bots."""
    text = f'seed = 1\nmax_game_secs = {max_game_secs}\n[teams.red]\nkind = "bot"\n'
    text += '[teams.blue]\nkind = "stub"\nresponse = "{}"\n'
    for role, reply in replies.items():
        text += f"[teams.blue.roles.{role}]\nresponse = '{json.dumps(reply)}'\n"
    return text


def stubs(max_game_secs: int) -> str:
    """A config with ten stub seats that reply `{}`."""
    text = f"seed = 1\nmax_game_secs = {max_game_secs}\n"
    return text + "".join(f'[teams.{team}]\nkind = "stub"\nresponse = "{{}}"\n' for team in TEAMS)


def record(text: str, out: Path, **kwargs: Any) -> dict[str, Any]:
    """Plays the match `text` configures into `out`; its result."""
    recorder = FileRecorder(out)
    return asyncio.run(run_match(parse_config(text), recorder=recorder, **kwargs))


def lines(path: Path) -> list[Any]:
    """Each line of `path`, read strictly as UTF-8, parsed as JSON."""
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]


def completion(text: str | None, reasoning: str | None = None) -> Completion:
    return Completion(
        text=text,
        reasoning=reasoning,
        latency_s=0.25,
        prompt_tokens=100,
        completion_tokens=20,
        reasoning_tokens=None,
        error=None,
        timed_out=False,
        attempts=1,
        finish_reason="stop",
        cached_tokens=80,
    )


class Model:
    """A model that replies `replies` in turn (the last repeats), keeping every message
    list it is sent; its call `fail_on` raises."""

    def __init__(self, *replies: Completion, fail_on: int | None = None) -> None:
        self.replies = replies or (completion("{}"),)
        self.fail_on = fail_on
        self.sent: list[Messages] = []

    async def complete(self, messages: Messages) -> Completion:
        self.sent.append(messages)
        if len(self.sent) == self.fail_on:
            raise RuntimeError("boom")
        return self.replies[min(len(self.sent), len(self.replies)) - 1]

    async def drop_connections(self) -> None:
        pass

    async def aclose(self) -> None:
        pass


def test_result_json_has_spec_fields(tmp_path: Path) -> None:
    result = record(mixed(), tmp_path / "match")
    saved = json.loads((tmp_path / "match" / "result.json").read_text(encoding="utf-8"))
    assert saved == json.loads(json.dumps(result))
    assert SPEC_RESULT_KEYS <= set(saved)
    assert (saved["end_reason"], saved["duration_secs"]) == ("time_cap", 60.0)
    assert len(saved["seats"]) == 10
    assert all(SPEC_SEAT_KEYS <= set(seat) for seat in saved["seats"])
    assert [seat["decisions"] for seat in saved["seats"]] == [15] * 5 + [0] * 5
    assert (tmp_path / "match" / "config.toml").read_text(encoding="utf-8") == mixed()


def test_replay_has_header_snapshots_commands_events_and_end(tmp_path: Path) -> None:
    result = record(mixed(), tmp_path)
    replay = lines(tmp_path / "replay.jsonl")
    catalog = Engine(1).catalog()
    assert replay[0] == {
        "type": "header",
        "format": 1,
        "seed": 1,
        "max_game_secs": 60,
        "rules_version": catalog["rules_version"],
        "map_version": catalog["map_version"],
        "balance_version": catalog["balance_version"],
        "engine_version": __version__,
        "harness_version": HARNESS_VERSION,
        "config": mixed(),
        "seats": [{"kind": "stub", "label": "stub"}] * 5 + [{"kind": "bot", "label": "bot"}] * 5,
    }
    by_type: dict[str, list[dict[str, Any]]] = {}
    for line in replay[1:]:
        by_type.setdefault(line["type"], []).append(line)
    assert set(by_type) == {"commands", "event", "snapshot", "end"}
    assert [snap["tick"] for snap in by_type["snapshot"]] == list(range(0, 1201, 10))
    assert set(by_type["snapshot"][0]) == {
        "type",
        "tick",
        "game_secs",
        "hash",
        "units",
        "teams",
        "objectives",
    }
    # One commands line per tick, each entry as the command log gave it.
    ticks = [line["tick"] for line in by_type["commands"]]
    assert ticks == sorted(set(ticks))
    assert all(e["tick"] == line["tick"] for line in by_type["commands"] for e in line["entries"])
    entries = [e for line in by_type["commands"] for e in line["entries"]]
    assert {e["source"] for e in entries} == {"agent", "auto_level", "bot"}
    assert entries[0] == {
        "tick": 0,
        "seat": 0,
        "source": "agent",
        "command": {"type": "push", "lane": "top"},
        "result": None,
    }
    events = [{"tick": e["tick"], "event": e["event"]} for e in by_type["event"]]
    assert all(set(e) == {"type", "tick", "event"} for e in by_type["event"])
    assert events[-1]["event"]["type"] == "game_over"
    assert (replay[-1]["type"], replay[-1]["outcome"]["reason"]) == ("end", "time_cap")
    assert replay[-1]["outcome"] == events[-1]["event"]["outcome"]
    # The end carries each seat's stats, so the commands' count and rejects are checked.
    assert set(replay[-1]) == {"type", "outcome", "seat_stats"}
    assert [(s["commands_issued"], s["commands_rejected"]) for s in replay[-1]["seat_stats"]] == [
        (s["commands_issued"], s["commands_rejected"]) for s in result["seats"]
    ]


def test_transcripts_have_every_call(tmp_path: Path) -> None:
    reply = completion(json.dumps(REPLIES["top"]), reasoning="push top")
    model = Model(reply)
    result = record(mixed(), tmp_path, adapters={0: model})
    transcripts = tmp_path / "transcripts"
    assert sorted(p.name for p in transcripts.iterdir()) == sorted(
        f"seat-{n}.{suffix}" for n in range(5) for suffix in ("system.txt", "jsonl")
    )
    for seat in result["seats"][:5]:
        calls = lines(transcripts / f"seat-{seat['seat']}.jsonl")
        assert len(calls) == seat["decisions"] == 15
        assert all(set(call) == TRANSCRIPT_KEYS for call in calls)
        assert [call["tick"] for call in calls] == list(range(0, 1200, 80))
    # Seat 0's transcript holds every prompt it was sent and every reply it gave.
    calls = lines(transcripts / "seat-0.jsonl")
    system = (transcripts / "seat-0.system.txt").read_text(encoding="utf-8")
    assert [m[0] for m in model.sent] == [{"role": "system", "content": system}] * 15
    assert [call["user_message"] for call in calls] == [m[1]["content"] for m in model.sent]
    first = calls[0]
    assert (first["tick"], first["game_secs"]) == (0, 0.0)
    assert (first["text"], first["reasoning"]) == (reply.text, "push top")
    assert first["usage"] == {
        "prompt_tokens": 100,
        "cached_tokens": 80,
        "completion_tokens": 20,
        "reasoning_tokens": None,
    }
    assert first["finish_reason"] == "stop"
    assert (first["latency_s"], first["attempts"], first["error"], first["timed_out"]) == (
        0.25,
        1,
        None,
        False,
    )
    assert first["slept_attempts"] == first["failed_attempts"] == []
    assert first["decision"]["valid"] is True
    assert first["decision"]["standing_order"] == REPLIES["top"]["standing_order"]
    assert first["issued"] == [
        {"command": {"type": "push", "lane": "top"}, "result": None},
        {"command": {"type": "buy", "item": "boots"}, "result": None},
    ]


def test_transcripts_survive_unpaired_surrogates(tmp_path: Path) -> None:
    """A reply and reasoning holding unpaired surrogates, which UTF-8 cannot encode, are
    written as valid JSON and read back as they were."""
    text = '\ud800 {"chat": "go"} \udfff'
    model = Model(completion(text, reasoning="\ud800"))
    result = record(stubs(8), tmp_path, adapters={0: model})
    assert result["end_reason"] == "time_cap"
    calls = lines(tmp_path / "transcripts" / "seat-0.jsonl")
    assert len(calls) == 2
    assert all((call["text"], call["reasoning"]) == (text, "\ud800") for call in calls)
    assert calls[0]["decision"]["chat"] == "go"
    assert (tmp_path / "transcripts" / "seat-0.jsonl").read_bytes().isascii()


def test_transcripts_of_calls_that_timed_out(tmp_path: Path) -> None:
    """A call that timed out has its line too: no text, no decision, nothing issued, and
    why."""
    fields = {"error": "timed out after 120 s", "timed_out": True, "latency_s": 120.0}
    reply = Completion(
        text=None,
        reasoning=None,
        prompt_tokens=None,
        completion_tokens=None,
        reasoning_tokens=None,
        attempts=1,
        **fields,
    )
    result = record(stubs(8), tmp_path, adapters={0: Model(reply)})
    seat = result["seats"][0]
    assert (seat["timeouts"], seat["adapter_errors"]) == (2, 0)
    calls = lines(tmp_path / "transcripts" / "seat-0.jsonl")
    assert [line["tick"] for line in calls] == [0, 80]
    for line in calls:
        assert set(line) == TRANSCRIPT_KEYS
        assert {
            key: line[key] for key in TRANSCRIPT_KEYS - {"tick", "game_secs", "user_message"}
        } == {
            "text": None,
            "reasoning": None,
            "provider": None,
            "model": None,
            "usage": {
                "prompt_tokens": None,
                "cached_tokens": None,
                "completion_tokens": None,
                "reasoning_tokens": None,
            },
            "decision": None,
            "issued": [],
            "slept_attempts": [],
            "failed_attempts": [],
            "finish_reason": None,
            "attempts": 1,
            **fields,
        }


def test_transcripts_list_the_failed_attempts_made_again(tmp_path: Path) -> None:
    """A call its provider failed is made again in its round; the line of the attempt
    that counts lists the failed one, whose error may hold anything, an unpaired
    surrogate too."""
    failed = Completion(
        text=None,
        reasoning=None,
        latency_s=3.5,
        prompt_tokens=None,
        completion_tokens=None,
        reasoning_tokens=None,
        error="gave up after 5 attempts; last error: HTTP 500 \ud800",
        timed_out=False,
        attempts=5,
        status=500,
    )

    async def instant(secs: float) -> None:
        pass

    result = record(
        stubs(8),
        tmp_path,
        adapters={0: Model(failed, completion("{}"))},
        clocks=Clocks(sleep=instant),
    )
    assert result["seats"][0]["adapter_errors"] == 1
    calls = lines(tmp_path / "transcripts" / "seat-0.jsonl")
    assert [line["failed_attempts"] for line in calls] == [
        [
            {
                "provider": None,
                "model": None,
                "usage": {
                    "prompt_tokens": None,
                    "cached_tokens": None,
                    "completion_tokens": None,
                    "reasoning_tokens": None,
                },
                "latency_s": 3.5,
                "attempts": 5,
                "error": "gave up after 5 attempts; last error: HTTP 500 \ud800",
                "timed_out": False,
            }
        ],
        [],
    ]
    assert calls[0]["text"] == "{}" and calls[0]["error"] is None


def test_a_transcript_line_says_who_served_its_reply_and_each_failed_attempt(
    tmp_path: Path,
) -> None:
    """The provider and model a response names, as OpenRouter names the provider it
    routed the call to, are in the line of the attempt that counts and in each failed
    attempt that carried them, so a quantized endpoint's calls can be found; the match
    still verifies, its replies read again."""
    failed = dataclasses.replace(
        completion(None),
        error="provider error: {'code': 502, 'message': 'Provider returned error'}",
        status=200,
        provider="Modal",
        model="thinkingmachines/inkling",
    )
    served = dataclasses.replace(
        completion("{}"), provider="Together", model="thinkingmachines/inkling"
    )

    async def instant(secs: float) -> None:
        pass

    adapters = {0: Model(failed, served)}
    record(stubs(8), tmp_path, adapters=adapters, clocks=Clocks(sleep=instant))
    calls = lines(tmp_path / "transcripts" / "seat-0.jsonl")
    assert [(line["provider"], line["model"]) for line in calls] == [
        ("Together", "thinkingmachines/inkling")
    ] * 2
    assert [(a["provider"], a["model"]) for a in calls[0]["failed_attempts"]] == [
        ("Modal", "thinkingmachines/inkling")
    ]
    stub = lines(tmp_path / "transcripts" / "seat-1.jsonl")
    assert {(line["provider"], line["model"]) for line in stub} == {(None, None)}
    assert verify_replay(tmp_path / "replay.jsonl") == VerifyReport(
        ok=True, ticks=160, snapshots_checked=17, transcript_lines=20, mismatches=[]
    )


def test_a_top_level_error_names_who_served_it_and_its_tokens_count(tmp_path: Path) -> None:
    """An HTTP 200 reply with its error at the top level, one of the two forms OpenRouter
    gives a generation that failed: the line's failed attempt names the provider and model
    that served it, and its tokens count in the seat's tokens and cost."""
    failure = {
        "id": "gen-1795430642-6gWd5yqNOcR4rpmZj49T",
        "object": "chat.completion",
        "model": "thinkingmachines/inkling",
        "provider": "Modal",
        "error": {"code": 502, "message": "Provider returned error"},
        "usage": {
            "prompt_tokens": 6000,
            "completion_tokens": 500,
            "prompt_tokens_details": {"cached_tokens": 2000},
        },
    }
    reply = {
        "object": "chat.completion",
        "model": "thinkingmachines/inkling",
        "provider": "Together",
        "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "{}"}}],
        "usage": {
            "prompt_tokens": 6000,
            "completion_tokens": 300,
            "prompt_tokens_details": {"cached_tokens": 4000},
        },
    }
    bodies = iter([failure])

    def provider(request: httpx.Request) -> httpx.Response:
        body = next(bodies, None)
        return httpx.Response(200, json=reply if body is None else body)

    async def instant(secs: float) -> None:
        pass

    model = OpenAICompatibleAdapter(
        base_url="https://api.example/v1",
        model="thinkingmachines/inkling",
        api_key_env=None,
        transport=httpx.MockTransport(provider),
    )
    config = """
        seed = 1
        max_game_secs = 8
        [teams.blue]
        kind = "llm"
        base_url = "https://api.example/v1"
        model = "thinkingmachines/inkling"
        input_price_per_mtok = 1.0
        output_price_per_mtok = 4.0
        cached_input_price_per_mtok = 0.25
        [teams.red]
        kind = "bot"
    """
    adapters = {0: model, **{n: StubAdapter("{}") for n in range(1, 5)}}
    result = record(config, tmp_path, adapters=adapters, clocks=Clocks(sleep=instant))
    first, second = lines(tmp_path / "transcripts" / "seat-0.jsonl")
    [failed] = first["failed_attempts"]
    assert (failed["provider"], failed["model"]) == ("Modal", "thinkingmachines/inkling")
    assert failed["usage"] == {
        "prompt_tokens": 6000,
        "cached_tokens": 2000,
        "completion_tokens": 500,
        "reasoning_tokens": None,
    }
    assert failed["error"].startswith("provider error: ") and not failed["timed_out"]
    assert (first["provider"], second["provider"], second["failed_attempts"]) == (
        "Together",
        "Together",
        [],
    )
    seat = result["seats"][0]
    assert (seat["adapter_errors"], seat["invalid_decisions"]) == (1, 0)
    assert (seat["prompt_tokens"], seat["cached_tokens"], seat["completion_tokens"]) == (
        18000,
        10000,
        1100,
    )
    # The failed attempt's tokens, then the two replies', at the prompt, cached, and
    # completion prices.
    spent = (4000 * 1.0 + 2000 * 0.25 + 500 * 4.0) + 2 * (2000 * 1.0 + 4000 * 0.25 + 300 * 4.0)
    assert seat["cost_usd"] == pytest.approx(spent / 1e6)


def test_refuses_non_empty_out_dir(tmp_path: Path) -> None:
    (tmp_path / "used").mkdir()
    (tmp_path / "used" / "result.json").write_text("{}", encoding="utf-8")
    with pytest.raises(FileExistsError, match="used"):
        FileRecorder(tmp_path / "used")
    (tmp_path / "file").write_text("", encoding="utf-8")
    with pytest.raises(FileExistsError):
        FileRecorder(tmp_path / "file")
    (tmp_path / "empty").mkdir()
    FileRecorder(tmp_path / "empty")
    FileRecorder(tmp_path / "new" / "match")
    assert (tmp_path / "new" / "match").is_dir()


def test_aborted_match_leaves_valid_files(tmp_path: Path) -> None:
    """A stub that raises on its third call aborts the match at its third round: every
    file parses line by line, and `result.json` and the replay say it was aborted. The
    round's other calls, in before it raised, are transcribed, issuing nothing."""
    with pytest.raises(RuntimeError, match="boom"):
        record(stubs(60), tmp_path, adapters={2: Model(fail_on=3)})
    result = json.loads((tmp_path / "result.json").read_text(encoding="utf-8"))
    assert (result["end_reason"], result["winner"], result["duration_secs"]) == (
        "aborted",
        None,
        8.0,
    )
    assert [seat["decisions"] for seat in result["seats"]] == [2] * 10
    assert tomllib.loads((tmp_path / "config.toml").read_text(encoding="utf-8")) == tomllib.loads(
        stubs(60)
    )
    transcripts = [lines(tmp_path / "transcripts" / f"seat-{n}.jsonl") for n in range(10)]
    assert [len(calls) for calls in transcripts] == [3, 3, 2] + [3] * 7
    assert all(calls[-1]["issued"] == [] for n, calls in enumerate(transcripts) if n != 2)
    replay = lines(tmp_path / "replay.jsonl")
    aborted = replay[-1]
    assert (aborted["type"], aborted["reason"], aborted["tick"]) == (
        "aborted",
        "RuntimeError: boom",
        160,
    )
    assert [(s["commands_issued"], s["commands_rejected"]) for s in aborted["seat_stats"]] == [
        (s["commands_issued"], s["commands_rejected"]) for s in result["seats"]
    ]
    assert [line["tick"] for line in replay if line["type"] == "snapshot"] == list(
        range(0, 161, 10)
    )
    assert sorted(p.name for p in tmp_path.iterdir()) == [
        "config.toml",
        "replay.jsonl",
        "result.json",
        "transcripts",
    ]
    assert verify_replay(tmp_path / "replay.jsonl") == VerifyReport(
        ok=True, ticks=160, snapshots_checked=17, transcript_lines=29, mismatches=[]
    )


def test_an_aborted_round_is_transcribed_and_verifies(tmp_path: Path) -> None:
    """Seat 0's call of the second round is refused, which aborts the match there. The
    round's other calls are counted and transcribed, issuing nothing, and it verifies."""
    refused = dataclasses.replace(
        completion(None),
        error="HTTP 401: bad key",
        status=401,
        prompt_tokens=None,
        completion_tokens=None,
        cached_tokens=None,
    )
    order = {"standing_order": {"type": "push", "lane": "top"}}
    models = {n: Model(completion(json.dumps(order))) for n in range(1, 5)}
    with pytest.raises(EndpointError):
        record(stubs(60), tmp_path, adapters={0: Model(completion("{}"), refused), **models})
    result = json.loads((tmp_path / "result.json").read_text(encoding="utf-8"))
    assert [s["prompt_tokens"] for s in result["seats"][:5]] == [100, 200, 200, 200, 200]
    assert [s["decisions"] for s in result["seats"]] == [1] * 10
    calls = {n: lines(tmp_path / "transcripts" / f"seat-{n}.jsonl") for n in range(10)}
    assert [len(calls[n]) for n in range(10)] == [1] + [2] * 9
    last = calls[1][1]
    assert (last["tick"], last["decision"]["standing_order"], last["issued"]) == (
        80,
        order["standing_order"],
        [],
    )
    assert verify_replay(tmp_path / "replay.jsonl") == VerifyReport(
        ok=True, ticks=80, snapshots_checked=9, transcript_lines=19, mismatches=[]
    )


def bots(seed: int, max_game_secs: int | None = None) -> str:
    """A config with ten bot seats."""
    cap = "" if max_game_secs is None else f"max_game_secs = {max_game_secs}\n"
    return f'seed = {seed}\n{cap}[teams.blue]\nkind = "bot"\n[teams.red]\nkind = "bot"\n'


def test_bot_match_replay_verifies(tmp_path: Path) -> None:
    """The bots' commands, issued inside `advance`, replay from the log on an engine
    without bots."""
    record(bots(2, max_game_secs=300), tmp_path)
    replay = lines(tmp_path / "replay.jsonl")
    sources = {
        e["source"] for line in replay if line["type"] == "commands" for e in line["entries"]
    }
    assert sources == {"bot"}
    report = verify_replay(tmp_path / "replay.jsonl")
    assert report == VerifyReport(
        ok=True, ticks=6000, snapshots_checked=601, transcript_lines=0, mismatches=[]
    )


def end_line(path: Path) -> dict[str, Any]:
    """The last line of the replay at `path`, read without parsing the others."""
    return json.loads(path.read_bytes().rstrip(b"\n").rsplit(b"\n", 1)[-1])


def test_core_destroyed_replay_verifies(tmp_path: Path) -> None:
    """A whole bot match that ends by a core destroyed off the 10-tick grid, as nearly
    every decisive match does, verifies, its last snapshot at the end included. It is
    the first seed from 1 whose match ends so."""
    for seed in range(1, 11):
        replay = tmp_path / f"seed-{seed}" / "replay.jsonl"
        record(bots(seed), replay.parent)
        outcome = end_line(replay)["outcome"]
        if outcome["reason"] == "core_destroyed" and outcome["tick"] % 10:
            break
    else:
        pytest.fail("no bot match of seeds 1 to 10 ends by a core destroyed off the grid")
    end = outcome["tick"]
    # Snapshots at every multiple of 10 up to the end, then one at the end.
    expected = VerifyReport(
        ok=True, ticks=end, snapshots_checked=end // 10 + 2, transcript_lines=0, mismatches=[]
    )
    assert verify_replay(replay) == expected


@pytest.mark.parametrize("interval", [4.0, 2.25])
def test_stub_match_replay_verifies(tmp_path: Path, interval: float) -> None:
    """Stub and bot seats in one match, rounds on the 10-tick grid or off it (every 45
    ticks)."""
    record(f"decision_interval = {interval}\n" + mixed(), tmp_path)
    replay = lines(tmp_path / "replay.jsonl")
    sources = {
        e["source"] for line in replay if line["type"] == "commands" for e in line["entries"]
    }
    assert sources == {"agent", "auto_level", "bot"}
    report = verify_replay(tmp_path / "replay.jsonl")
    # A line for each of the 5 stub seats' rounds, at ticks 0, 80, ... or 0, 45, ...
    calls = 5 * math.ceil(1200 / (interval * 20))
    assert report == VerifyReport(
        ok=True, ticks=1200, snapshots_checked=121, transcript_lines=calls, mismatches=[]
    )


def test_attack_unit_without_cast_verifies(tmp_path: Path) -> None:
    """A model's attack_unit without a cast, or with a null one, is issued and
    transcribed as the replay logs it, with `cast: []`."""
    attack: dict[str, Any] = {"type": "attack_unit", "target": 7}
    replies = {
        **REPLIES,
        "top": {"standing_order": attack},
        "mid": {"standing_order": {**attack, "cast": None}},
    }
    record(mixed(replies=replies), tmp_path)
    for seat in (0, 2):
        (first, *_) = lines(tmp_path / "transcripts" / f"seat-{seat}.jsonl")
        command = {"type": "attack_unit", "target": 7, "cast": []}
        assert first["issued"] == [{"command": command, "result": "not_visible"}]
    report = verify_replay(tmp_path / "replay.jsonl")
    assert report == VerifyReport(
        ok=True, ticks=1200, snapshots_checked=121, transcript_lines=75, mismatches=[]
    )


def test_points_finer_than_the_engine_keeps_verify(tmp_path: Path) -> None:
    """A point the engine's 32-bit floats cannot hold is issued and transcribed as the
    replay logs it: the nearest such floats."""
    replies = {
        **REPLIES,
        "top": {"standing_order": {"type": "move_to", "point": [5333.3333, 4666.6667]}},
        "mid": {"actions": [{"type": "ping", "point": [16777217, 1.1], "kind": "danger"}]},
    }
    record(mixed(replies=replies), tmp_path)
    issued = {
        n: lines(tmp_path / "transcripts" / f"seat-{n}.jsonl")[0]["issued"][0]["command"]
        for n in (0, 2)
    }
    assert issued[0]["point"] == [5333.3335, 4666.6665]
    assert issued[2]["point"] == [16777216.0, 1.1]
    report = verify_replay(tmp_path / "replay.jsonl")
    assert report == VerifyReport(
        ok=True, ticks=1200, snapshots_checked=121, transcript_lines=75, mismatches=[]
    )


def test_verify_without_transcripts_checks_the_replay_alone(tmp_path: Path) -> None:
    record(mixed(), tmp_path / "out")
    replay = tmp_path / "replay.jsonl"
    replay.write_bytes((tmp_path / "out" / "replay.jsonl").read_bytes())
    report = verify_replay(replay)
    assert report == VerifyReport(
        ok=True, ticks=1200, snapshots_checked=121, transcript_lines=None, mismatches=[]
    )


Transcripts = dict[int, list[dict[str, Any]]]


def push_bot(transcripts: Transcripts) -> str:
    """Seat 0's second reply rewritten to push bot, which is not what it decided."""
    transcripts[0][1]["text"] = json.dumps({"standing_order": {"type": "push", "lane": "bot"}})
    return (
        "transcripts/seat-0.jsonl line 2: its decision's standing_order is"
        ' {"type":"push","lane":"top"}, and its text reads as {"type":"push","lane":"bot"}'
    )


def other_chat(transcripts: Transcripts) -> str:
    transcripts[2][0]["decision"]["chat"] = "top"
    return (
        'transcripts/seat-2.jsonl line 1: its decision\'s chat is "top",'
        ' and its text reads as "mid"'
    )


def refused(transcripts: Transcripts) -> str:
    """Seat 1's third command recorded as refused, which the replay accepted."""
    issued = transcripts[1][2]["issued"]
    issued[0]["result"] = "dead"
    command = '{"command":{"type":"clear_camp","camp":"blue haste camp"}'
    return (
        f'transcripts/seat-1.jsonl line 3: it issued [{command},"result":"dead"}}], and the'
        f' replay has seat 1\'s commands at tick 160 as [{command},"result":null}}]'
    )


def dropped(transcripts: Transcripts) -> str:
    """Seat 4's first line gone: its second then stands first, where the first round's
    line is due."""
    del transcripts[4][0]
    return "transcripts/seat-4.jsonl line 1: its tick is 80, and seat 4's next round is at tick 0"


def bot_seat(transcripts: Transcripts) -> str:
    transcripts[7] = transcripts[0]
    return "transcripts/seat-7.jsonl: seat 7 is a bot's, which makes no calls"


@pytest.mark.parametrize("tamper", [push_bot, other_chat, refused, dropped, bot_seat])
def test_a_tampered_transcript_does_not_verify(
    tmp_path: Path, tamper: Callable[[Transcripts], str]
) -> None:
    """Each transcript line's reply must read again as its decision, and what it issued
    must be the replay's commands for its seat and tick, and every one of them must be
    in a line."""
    record(mixed(), tmp_path)
    directory = tmp_path / "transcripts"
    transcripts = {n: lines(directory / f"seat-{n}.jsonl") for n in range(5)}
    mismatch = tamper(transcripts)
    for n, calls in transcripts.items():
        write(directory / f"seat-{n}.jsonl", calls)
    report = verify_replay(tmp_path / "replay.jsonl")
    assert (report.ok, report.ticks, report.snapshots_checked) == (False, 1200, 121)
    assert report.mismatches == [mismatch]


def no_invalid_line(transcripts: Transcripts) -> str:
    """Seat 3's invalid second reply deleted, which issued nothing."""
    assert transcripts[3][1]["decision"]["valid"] is False
    del transcripts[3][1]
    return "transcripts/seat-3.jsonl line 2: its tick is 160, and seat 3's next round is at tick 80"


def no_last_line(transcripts: Transcripts) -> str:
    del transcripts[3][-1]
    return (
        "transcripts/seat-3.jsonl ends after line 14, and seat 3's round at tick 1120 has no line"
    )


def invented_line(transcripts: Transcripts) -> str:
    """Seat 3's invalid second reply made twice, which the replay has nothing against."""
    transcripts[3].insert(2, transcripts[3][1])
    return "transcripts/seat-3.jsonl line 3: its tick is 80, and seat 3's next round is at tick 160"


def line_past_the_end(transcripts: Transcripts) -> str:
    transcripts[3].append({**transcripts[3][-1], "tick": 1200, "game_secs": 60.0})
    return "transcripts/seat-3.jsonl line 16: its tick is 1200, past the match's rounds"


def no_transcript(transcripts: Transcripts) -> str:
    del transcripts[3]
    return "transcripts/seat-3.jsonl is missing, and seat 3's round at tick 0 has no line"


def empty_transcript(transcripts: Transcripts) -> str:
    transcripts[3] = []
    return "transcripts/seat-3.jsonl is empty, and seat 3's round at tick 0 has no line"


@pytest.mark.parametrize(
    "tamper",
    [
        no_invalid_line,
        no_last_line,
        invented_line,
        line_past_the_end,
        no_transcript,
        empty_transcript,
    ],
)
def test_a_transcript_must_have_one_line_a_round(
    tmp_path: Path, tamper: Callable[[Transcripts], str]
) -> None:
    """Each model seat's transcript has a line for each round, at its tick, in order, so
    a line deleted or added is caught though it issued nothing: here seat 3's, whose
    replies are invalid but the first."""
    seat_3 = Model(completion(json.dumps(REPLIES["bot"])), completion("nonsense"))
    record(mixed(), tmp_path, adapters={3: seat_3})
    directory = tmp_path / "transcripts"
    transcripts = {n: lines(directory / f"seat-{n}.jsonl") for n in range(5)}
    mismatch = tamper(transcripts)
    for n in range(5):
        (directory / f"seat-{n}.jsonl").unlink()
    for n, calls in transcripts.items():
        write(directory / f"seat-{n}.jsonl", calls)
    report = verify_replay(tmp_path / "replay.jsonl")
    assert (report.ok, report.ticks, report.snapshots_checked) == (False, 1200, 121)
    assert report.mismatches == [mismatch]


def write(path: Path, replay: list[Any]) -> Path:
    path.write_text("".join(json.dumps(line) + "\n" for line in replay), encoding="utf-8")
    return path


def under_harness(out: Path, version: Any) -> None:
    """Rewrites the replay header in `out` as recorded under harness `version`, or, with
    `ABSENT`, without one."""
    replay = lines(out / "replay.jsonl")
    if version is ABSENT:
        del replay[0]["harness_version"]
    else:
        replay[0]["harness_version"] = version
    write(out / "replay.jsonl", replay)


# A key left out.
ABSENT = object()


def test_replies_recorded_under_an_older_harness_are_not_read_again(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """For a build at version 2, which knows versions 1 and 2, a reply version 1 read
    otherwise than it does not fail verify, which says it did not read the replies
    again."""
    monkeypatch.setattr("moba_env.replay.HARNESS_VERSION", 2)
    record(mixed(), tmp_path)
    seat_0 = tmp_path / "transcripts" / "seat-0.jsonl"
    transcripts = {0: lines(seat_0)}
    push_bot(transcripts)
    write(seat_0, transcripts[0])
    under_harness(tmp_path, 1)
    note = "transcripts recorded with harness version 1, this is 2: not re-parsed"
    assert verify_replay(tmp_path / "replay.jsonl") == VerifyReport(
        ok=True,
        ticks=1200,
        snapshots_checked=121,
        transcript_lines=75,
        mismatches=[],
        notes=[note],
    )


@pytest.mark.parametrize(
    "version",
    [ABSENT, HARNESS_VERSION + 1, 0, -1, "1", True, 1.0, None],
    ids=lambda version: "absent" if version is ABSENT else repr(version),
)
def test_a_harness_version_this_build_never_had_does_not_verify(
    tmp_path: Path, version: Any
) -> None:
    """Every harness records its version, and only the versions up to this build's were
    ever recorded, so a header without one, or with any other, is a mismatch."""
    record(mixed(8), tmp_path)
    under_harness(tmp_path, version)
    report = verify_replay(tmp_path / "replay.jsonl")
    shown = "no harness version" if version is ABSENT else f"harness version {json.dumps(version)}"
    never = f"which this build never had: it is at version {HARNESS_VERSION}"
    assert report.mismatches == [f"line 1: recorded with {shown}, {never}"]


@pytest.mark.parametrize("tamper", [refused, no_last_line, invented_line, no_transcript])
def test_transcripts_recorded_under_another_harness_are_checked_but_their_replies(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, tamper: Callable[[Transcripts], str]
) -> None:
    """Under an older harness version, here version 1 for a build at version 2, each
    line must still be of its round and have issued the replay's commands."""
    monkeypatch.setattr("moba_env.replay.HARNESS_VERSION", 2)
    record(mixed(), tmp_path)
    directory = tmp_path / "transcripts"
    transcripts = {n: lines(directory / f"seat-{n}.jsonl") for n in range(5)}
    mismatch = tamper(transcripts)
    for n in range(5):
        (directory / f"seat-{n}.jsonl").unlink()
    for n, calls in transcripts.items():
        write(directory / f"seat-{n}.jsonl", calls)
    under_harness(tmp_path, 1)
    report = verify_replay(tmp_path / "replay.jsonl")
    assert (report.ok, report.mismatches) == (False, [mismatch])


def test_tampered_replay_fails(tmp_path: Path) -> None:
    record(mixed(), tmp_path)
    replay = lines(tmp_path / "replay.jsonl")
    [line] = [line for line in replay if line["type"] == "commands" and line["tick"] == 0]
    [entry] = [e for e in line["entries"] if e["command"]["type"] == "move_to"]
    entry["command"]["point"] = [5000.5, 6000.25]
    report = verify_replay(write(tmp_path / "tampered.jsonl", replay))
    assert (report.ok, report.ticks, report.snapshots_checked) == (False, 0, 1)
    assert len(report.mismatches) == 1
    assert "tick 10: the state hash is" in report.mismatches[0]


@pytest.fixture(scope="module")
def short_replay(tmp_path_factory: pytest.TempPathFactory) -> list[Any]:
    """The replay of an 8-second `mixed` match, read."""
    out = tmp_path_factory.mktemp("short")
    record(mixed(8), out)
    return lines(out / "replay.jsonl")


def where(replay: list[Any], kind: str, tick: int | None = None) -> int:
    """The index of the first line of `kind`, at `tick` if given."""
    return next(
        i
        for i, line in enumerate(replay)
        if line["type"] == kind and (tick is None or line["tick"] == tick)
    )


def changed(kind: str, tick: int | None, change: Callable[[dict[str, Any]], Any]) -> Any:
    """A damage that applies `change` to the first line of `kind` (at `tick`)."""

    def damage(replay: list[Any]) -> list[Any]:
        change(replay[where(replay, kind, tick)])
        return replay

    return damage


def dropped(kind: str, tick: int | None = None) -> Any:
    def damage(replay: list[Any]) -> list[Any]:
        del replay[where(replay, kind, tick)]
        return replay

    return damage


def swapped(kind: str, tick: int, other: int) -> Any:
    def damage(replay: list[Any]) -> list[Any]:
        i, j = where(replay, kind, tick), where(replay, kind, other)
        replay[i], replay[j] = replay[j], replay[i]
        return replay

    return damage


def text(damage: Callable[[str], str]) -> Any:
    """A damage to the replay's text."""
    return lambda replay: damage("".join(json.dumps(line) + "\n" for line in replay))


def first_entry(line: dict[str, Any]) -> dict[str, Any]:
    return line["entries"][0]


# A command seat 0 has rejected at tick 0, as the command log gives it.
NOT_OWNED = {
    "tick": 0,
    "seat": 0,
    "source": "agent",
    "command": {"type": "use_potion"},
    "result": "not_owned",
}


def sourced(replay: list[Any], source: str, other: str) -> list[Any]:
    """The replay with every command from `source` coming from `other` instead."""
    for line in replay:
        for entry in line.get("entries", []):
            if entry["source"] == source:
                entry["source"] = other
    return replay


def drop_a_rejected_command(replay: list[Any]) -> list[Any]:
    """The replay without the first command it records as rejected."""
    entries = (line["entries"] for line in replay if line["type"] == "commands")
    issued = next(e for e in entries if any(entry["result"] is not None for entry in e))
    issued.remove(next(entry for entry in issued if entry["result"] is not None))
    return replay


DAMAGES: dict[str, tuple[Any, str]] = {
    "result changed": (
        changed("commands", 0, lambda line: first_entry(line).update(result="not_enough_gold")),
        "line 3: tick 0: seat 0's command",
    ),
    "command raises": (
        changed("commands", 0, lambda line: first_entry(line).update(command={"type": "x"})),
        "raised ValueError",
    ),
    "source not text": (
        changed("commands", 0, lambda line: first_entry(line).update(source=3)),
        "raised TypeError",
    ),
    "entry tick changed": (
        changed("commands", 0, lambda line: first_entry(line).update(tick=1)),
        "tick 0: seat 0's command",
    ),
    "commands dropped": (
        dropped("commands", 0),
        "line 3: tick 0: auto_level spends seat 0's skill points as",
    ),
    "hash changed": (
        changed("snapshot", 50, lambda line: line.update(hash=line["hash"] ^ 1)),
        "tick 50: the state hash is",
    ),
    "unit changed": (
        changed("snapshot", 50, lambda line: line["units"][0].update(hp=1.5)),
        "tick 50: the snapshot differs",
    ),
    "snapshot dropped": (dropped("snapshot", 50), "no snapshot at tick 50"),
    "first snapshot dropped": (dropped("snapshot", 0), "no snapshot at tick 0"),
    "last snapshot dropped": (dropped("snapshot", 160), "the game has not ended"),
    "event dropped": (dropped("event"), "tick 160: event 0 replays as"),
    "event changed": (
        changed("event", None, lambda line: line["event"].update(type="titan")),
        "tick 160: event 0 replays as",
    ),
    # A rejected command changes no state, so only the seats' stats at the end show it.
    "rejected command added": (
        changed("commands", 0, lambda line: line["entries"].insert(0, NOT_OWNED)),
        "the end: seat 0's stats replay as",
    ),
    "rejected command dropped": (drop_a_rejected_command, "the end: seat"),
    "seat stats changed": (
        changed("end", None, lambda line: line["seat_stats"][9].update(commands_issued=0)),
        "the end: seat 9's stats replay as",
    ),
    "end turned aborted": (
        lambda replay: replay[:-1] + [{**replay[-1], "type": "aborted", "reason": "x", "tick": 0}],
        "the aborted line at tick 0 comes after tick 160",
    ),
    "outcome changed": (
        changed("end", None, lambda line: line["outcome"].update(winner="blue")),
        "the outcome is",
    ),
    # The header's seats and config say who played: they must agree.
    "seats reversed": (
        changed("header", None, lambda line: line["seats"].reverse()),
        "the header's seat 0 is",
    ),
    "a label changed": (
        changed("header", None, lambda line: line["seats"][9].update(label="gpt")),
        "the header's seat 9 is",
    ),
    "config seed changed": (
        changed(
            "header",
            None,
            lambda line: line.update(config=line["config"].replace("seed = 1", "seed = 99")),
        ),
        "the header's seed is 1, its config's 99",
    ),
    "config cap changed": (
        changed(
            "header",
            None,
            lambda line: line.update(config=line["config"].replace("secs = 8", "secs = 9")),
        ),
        "the header's max_game_secs is 8, its config's 9",
    ),
    "config not a match": (
        changed("header", None, lambda line: line.update(config="seed = 99\n")),
        "the header's config does not parse: teams: missing",
    ),
    # Only a bot seat's commands come from its bot.
    "agent sources made bot": (
        lambda replay: sourced(replay, "agent", "bot"),
        'seat 0\'s command {"type":"push","lane":"top"} has source "bot", and the header says',
    ),
    "bot sources made agent": (
        lambda replay: sourced(replay, "bot", "agent"),
        'has source "agent", and the header says seat 5 is "bot"',
    ),
    # Rules changed since: the verifier says so before replaying anything.
    "other rules": (
        changed("header", None, lambda line: line.update(rules_version=line["rules_version"] - 1)),
        "line 1: recorded with rules version 1, this engine is 2",
    ),
    "rules missing": (changed("header", None, lambda line: line.pop("rules_version")), "KeyError"),
    "other map": (
        changed("header", None, lambda line: line.update(map_version=line["map_version"] + 1)),
        "map_version",
    ),
    "other format": (changed("header", None, lambda line: line.update(format=2)), "format 2"),
    "seed missing": (changed("header", None, lambda line: line.pop("seed")), "KeyError"),
    "hash missing": (changed("snapshot", 50, lambda line: line.pop("hash")), "KeyError"),
    "entries not a list": (
        changed("commands", 0, lambda line: line.update(entries="x")),
        "malformed commands line",
    ),
    "header not first": (lambda replay: replay[1:2] + replay[:1] + replay[2:], "header"),
    "second header": (lambda replay: replay[:1] + replay, "a second header"),
    "unknown type": (
        lambda replay: replay[:2] + [{"type": "x"}] + replay[2:],
        'unknown line type "x"',
    ),
    "not an object": (lambda replay: replay[:2] + [[1]] + replay[2:], "not a JSON object"),
    "commands out of order": (
        swapped("commands", 2, 4),
        "the commands line at tick 2 comes after tick 4",
    ),
    "line after the end": (lambda replay: replay + replay[-2:-1], "after the end"),
    "end missing": (lambda replay: replay[:-1], "without an end or aborted line"),
    "cut mid-line": (text(lambda t: t[:-10]), "not valid JSON"),
    "not JSON": (text(lambda t: "garbage\n" + t), "line 1: not valid JSON"),
    "nested too deep": (
        text(lambda t: "[" * 1_000_000 + "]" * 1_000_000 + "\n" + t),
        "line 1: not valid JSON",
    ),
    "empty": (text(lambda t: ""), "the replay is empty"),
}


@pytest.mark.parametrize("damage", DAMAGES)
def test_damaged_replay_fails(tmp_path: Path, short_replay: list[Any], damage: str) -> None:
    """A replay changed, cut, or out of order does not verify, and says where."""
    harm, said = DAMAGES[damage]
    damaged = harm(json.loads(json.dumps(short_replay)))
    path = tmp_path / "replay.jsonl"
    if isinstance(damaged, str):
        path.write_text(damaged, encoding="utf-8")
    else:
        write(path, damaged)
    report = verify_replay(path)
    assert not report.ok
    assert len(report.mismatches) == 1
    assert said in report.mismatches[0], report.mismatches


# The ticks between two rounds, at the default decision_interval.
ROUND_TICKS = 80


def forged(
    monkeypatch: pytest.MonkeyPatch,
    tick: int,
    seat: int,
    command: dict[str, Any],
    source: str,
) -> None:
    """Has the match issue `command` for `seat` under `source` at `tick`, after the
    round's commands at a round's tick, else after the snapshot at it, so the replay
    holds it as if a player had issued it."""
    play_to, snapshot = runner._Match._play_to, FileRecorder.snapshot

    def forging_play_to(self: Any, target: int) -> None:
        if self.engine.tick == tick:
            self.engine.issue(seat, command, source=source)
        play_to(self, target)

    def forging_snapshot(self: Any, snap: dict[str, Any]) -> None:
        snapshot(self, snap)
        if snap["tick"] == tick and tick % ROUND_TICKS:
            self._engine.issue(seat, command, source=source)

    monkeypatch.setattr(runner._Match, "_play_to", forging_play_to)
    monkeypatch.setattr(FileRecorder, "snapshot", forging_snapshot)


MOVE = {"type": "move_to", "point": [9000.0, 9000.0]}


@pytest.mark.parametrize(
    ("auto_level", "tick", "source", "mismatch"),
    [
        (True, 90, "xyz", 'has source "xyz", which is not "agent", "auto_level", or "bot"'),
        (True, 80, "auto_level", "is not one auto_level spends for seat 1 at tick 80"),
        (True, 90, "auto_level", "is not one auto_level spends for seat 1 at tick 90"),
        (False, 80, "auto_level", 'has source "auto_level", and the header\'s config has it off'),
    ],
    ids=["unknown source", "auto_level at a round", "auto_level between rounds", "auto_level off"],
)
def test_a_command_under_a_source_no_player_issues_it_under_does_not_verify(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    auto_level: bool,
    tick: int,
    source: str,
    mismatch: str,
) -> None:
    """Only the runner's sources may be in a replay: `agent` for a model's commands, which
    the transcripts check, `auto_level` for the skill points it spends for a model seat,
    which verify spends again to check, and `bot`."""
    forged(monkeypatch, tick, 1, MOVE, source)
    record(f"auto_level = {str(auto_level).lower()}\n" + mixed(), tmp_path)
    report = verify_replay(tmp_path / "replay.jsonl")
    assert not report.ok
    what = f"tick {tick}: seat 1's command {json.dumps(MOVE, separators=(',', ':'))} "
    assert report.mismatches[0].endswith(what + mismatch), report.mismatches


def test_skill_points_spent_otherwise_than_auto_level_spends_them_do_not_verify(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A runner that spent seat 0's skill points by another level order: verify spends
    them by the champion's and finds the replay's are not those."""
    init = runner._Match.__init__

    def reversed_order(self: Any, *args: Any) -> None:
        init(self, *args)
        self.seats[0].level_order = self.seats[0].level_order[::-1]

    monkeypatch.setattr(runner._Match, "__init__", reversed_order)
    record(mixed(), tmp_path)
    report = verify_replay(tmp_path / "replay.jsonl")
    assert not report.ok
    assert "tick 0: auto_level spends seat 0's skill points as " in report.mismatches[0]


def withholding(monkeypatch: pytest.MonkeyPatch, withheld: Callable[[int, int], bool]) -> None:
    """Has the runner spend no skill points for a seat at a round's tick where
    `withheld(seat, tick)`, as a runner other than this one might."""
    spend = runner.auto_level

    def forged(engine: Engine, seat: int, level_order: list[str]) -> None:
        if not withheld(seat, engine.tick):
            spend(engine, seat, level_order)

    monkeypatch.setattr(runner, "auto_level", forged)


@pytest.mark.parametrize(
    ("withheld", "seat"),
    [(lambda seat, tick: seat >= 5, 5), (lambda seat, tick: (seat, tick) == (9, 0), 9)],
    ids=["a team's withheld", "a seat's put off a round"],
)
def test_skill_points_auto_level_did_not_spend_do_not_verify(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    withheld: Callable[[int, int], bool],
    seat: int,
) -> None:
    """Ten stub seats that reply `{}`: the first round's skill points of Red's seats, or
    of seat 9 alone till the next round, are not spent. Verify spends every model seat's
    at each round, so it finds those the replay does not have."""
    withholding(monkeypatch, withheld)
    record(stubs(8), tmp_path)
    report = verify_replay(tmp_path / "replay.jsonl")
    assert not report.ok
    [mismatch] = report.mismatches
    assert f"tick 0: auto_level spends seat {seat}'s skill points as " in mismatch
    assert mismatch.endswith(", recorded as nothing"), mismatch


def test_a_round_with_no_commands_line_still_spends_skill_points(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """No seat spends its first round's skill points, so the round at tick 0 issues
    nothing and the replay has no commands line there: verify spends them there all the
    same, and finds the replay without them."""
    withholding(monkeypatch, lambda seat, tick: tick == 0)
    record(stubs(8), tmp_path)
    replay = lines(tmp_path / "replay.jsonl")
    assert next(line["tick"] for line in replay if line["type"] == "commands") == 80
    report = verify_replay(tmp_path / "replay.jsonl")
    level_up = {"type": "level_up", "ability": "Q"}
    entry = {"tick": 0, "seat": 0, "source": "auto_level", "command": level_up, "result": None}
    spent = json.dumps(entry, separators=(",", ":"))
    assert report.mismatches == [
        f"line 3: tick 0: auto_level spends seat 0's skill points as {spent}, recorded as nothing"
    ]


def test_skill_points_withheld_at_a_round_between_snapshots_do_not_verify(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Rounds every 45 ticks, off the 10-tick grid but every other one: Blue pushes from
    the first round on, issuing nothing after it, and the runner spends no skill points
    at the rounds off the grid. Verify stops at each round's tick to spend them, so it
    finds the first such round that should have spent some."""
    withholding(monkeypatch, lambda seat, tick: tick % SNAPSHOT_TICKS != 0)
    push = json.dumps({"standing_order": {"type": "push", "lane": "mid"}})
    blue = {n: StubAdapter([push, "{}"]) for n in range(5)}
    record("decision_interval = 2.25\n" + stubs(300), tmp_path, adapters=blue)
    replay = lines(tmp_path / "replay.jsonl")
    ticks = {line["tick"] for line in replay if line["type"] == "commands"}
    assert not [tick for tick in ticks if tick % 90 == 45]
    report = verify_replay(tmp_path / "replay.jsonl")
    [mismatch] = report.mismatches
    found = re.search(r"tick (\d+): auto_level spends seat [0-4]'s skill points as ", mismatch)
    assert found is not None, mismatch
    assert int(found[1]) % 90 == 45
    assert mismatch.endswith(", recorded as nothing"), mismatch


def test_an_agent_command_after_its_seat_s_skill_points_does_not_verify(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A model's command at a round's tick after the skill points auto_level spent for
    its seat there, which the runner spends after the seat's decision: it does not
    verify, even with no transcripts to check it against."""
    forged(monkeypatch, 80, 1, MOVE, "agent")
    record(mixed(), tmp_path / "out")
    replay = tmp_path / "replay.jsonl"
    replay.write_bytes((tmp_path / "out" / "replay.jsonl").read_bytes())
    report = verify_replay(replay)
    assert not report.ok
    move = json.dumps(MOVE, separators=(",", ":"))
    assert report.mismatches[0].endswith(
        f"tick 80: seat 1's command {move} comes after its skill points auto_level spends"
    ), report.mismatches


def test_a_match_aborted_partway_through_a_round_verifies_without_the_seats_after(
    tmp_path: Path,
) -> None:
    """Writing seat 2's transcript fails in the first round, so the runner never reaches
    seats 3 to 9, whose skill points stay unspent: verify spends none for them."""
    record_aborted(stubs(8), tmp_path, "call", 0, seat=2)
    replay = lines(tmp_path / "replay.jsonl")
    [commands] = [line for line in replay if line["type"] == "commands"]
    assert [e["seat"] for e in commands["entries"]] == [0, 1, 2]
    report = verify_replay(tmp_path / "replay.jsonl")
    assert (report.ok, report.mismatches) == (True, [])


def test_an_agent_command_between_rounds_does_not_verify(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A model's command at tick 90, between two rounds, which no transcript line
    issued."""
    forged(monkeypatch, 90, 1, MOVE, "agent")
    record(mixed(), tmp_path)
    report = verify_replay(tmp_path / "replay.jsonl")
    issued = json.dumps([{"command": MOVE, "result": None}], separators=(",", ":"))
    assert report == VerifyReport(
        ok=False,
        ticks=1200,
        snapshots_checked=121,
        transcript_lines=75,
        mismatches=[
            f"the replay has seat 1's commands at tick 90, {issued}, in no transcript line"
        ],
    )


def test_snapshot_off_the_grid_fails(tmp_path: Path) -> None:
    """A true snapshot at tick 45 (stub seats that reply `{}` issue nothing after tick
    0) is still one off the 10-tick grid before the game's end."""
    record(stubs(8), tmp_path)
    replay = lines(tmp_path / "replay.jsonl")
    engine = Engine(1, max_game_secs=8)
    for entry in replay[where(replay, "commands", 0)]["entries"]:
        engine.issue(entry["seat"], entry["command"], source=entry["source"])
    engine.advance(45)
    replay.insert(where(replay, "snapshot", 50), {"type": "snapshot", **engine.snapshot()})
    report = verify_replay(write(tmp_path / "off.jsonl", replay))
    assert (report.ok, report.ticks) == (False, 40)
    assert report.mismatches[0].endswith(
        "a snapshot at tick 45, off the grid, before the game's end"
    )


class FailsAt(FileRecorder):
    """A `FileRecorder` whose `call` for seat `seat`, or whose `snapshot`, fails at tick
    `tick` as a full disk would."""

    def __init__(self, out_dir: Path, where: str, tick: int, seat: int | None = None) -> None:
        super().__init__(out_dir)
        self.where, self.tick, self.seat = where, tick, seat

    def call(self, seat: int, record: CallRecord) -> None:
        if (self.where, record.tick, seat) == ("call", self.tick, self.seat):
            raise OSError("disk full")
        super().call(seat, record)

    def snapshot(self, snap: dict[str, Any]) -> None:
        if (self.where, snap["tick"]) == ("snapshot", self.tick):
            raise OSError("disk full")
        super().snapshot(snap)


class DiskFull(FailsAt):
    """A `FailsAt` on a disk that is then full, so that `result.json` fails to write
    too, as do the replay's lines after the first `lines_left`."""

    def __init__(self, out_dir: Path, where: str, tick: int, lines_left: int) -> None:
        super().__init__(out_dir, where, tick)
        self.lines_left = lines_left
        self.full = False

    def snapshot(self, snap: dict[str, Any]) -> None:
        try:
            super().snapshot(snap)
        except OSError:
            self.full = True
            raise

    def _write(self, line: dict[str, Any]) -> None:
        if self.full:
            if self.lines_left == 0:
                raise OSError("disk still full")
            self.lines_left -= 1
        super()._write(line)

    def _write_result(self, result: dict[str, Any]) -> None:
        if self.full:
            raise OSError("no room for result.json")
        super()._write_result(result)


def test_an_abort_that_cannot_record_all_of_itself_records_what_it_can(tmp_path: Path) -> None:
    """With `result.json` failing to write, the replay's tail is still written and every
    file closed; the error raised is the match's, which says that recording the abort
    failed too."""
    recorder = DiskFull(tmp_path, "snapshot", 80, lines_left=3)
    with pytest.raises(OSError, match="disk full") as raised:
        asyncio.run(run_match(parse_config(mixed(8)), recorder=recorder))
    assert raised.value.__notes__ == [
        "recording the abort failed too: OSError: no room for result.json"
    ]
    assert not (tmp_path / "result.json").exists()
    assert recorder._replay is None and recorder._transcripts == {}
    assert lines(tmp_path / "replay.jsonl")[-1]["type"] == "aborted"
    report = verify_replay(tmp_path / "replay.jsonl")
    assert (report.ok, report.ticks) == (True, 70)


def test_an_abort_whose_replay_tail_fails_still_writes_its_result(tmp_path: Path) -> None:
    recorder = DiskFull(tmp_path, "snapshot", 80, lines_left=0)
    recorder._write_result = super(DiskFull, recorder)._write_result  # type: ignore[method-assign]
    with pytest.raises(OSError, match="disk full") as raised:
        asyncio.run(run_match(parse_config(mixed(8)), recorder=recorder))
    assert raised.value.__notes__ == ["recording the abort failed too: OSError: disk still full"]
    result = json.loads((tmp_path / "result.json").read_text(encoding="utf-8"))
    assert (result["end_reason"], result["abort_reason"]) == ("aborted", "OSError: disk full")
    assert recorder._replay is None


def record_aborted(text: str, out: Path, where: str, tick: int, seat: int | None = None) -> None:
    with pytest.raises(OSError, match="disk full"):
        asyncio.run(run_match(parse_config(text), recorder=FailsAt(out, where, tick, seat)))


def test_aborted_replay_keeps_the_round_it_stopped_in(tmp_path: Path) -> None:
    """Writing seat 3's transcript fails in the round at tick 80, after seats 0 to 3
    issued their decisions: those commands reach the replay, and it verifies."""
    record_aborted(mixed(8), tmp_path, "call", 80, seat=3)
    replay = lines(tmp_path / "replay.jsonl")
    last = replay[where(replay, "snapshot", 80) + 1 :]
    assert [line["type"] for line in last] == ["commands", "aborted"]
    assert {e["seat"] for e in last[0]["entries"]} == {0, 1, 2, 3}
    assert {e["tick"] for e in last[0]["entries"]} == {80}
    assert (last[1]["reason"], last[1]["tick"]) == ("OSError: disk full", 80)
    # Seat 3's transcript line at tick 80 is missing, as its write failed.
    report = verify_replay(tmp_path / "replay.jsonl")
    assert report == VerifyReport(
        ok=True, ticks=80, snapshots_checked=9, transcript_lines=8, mismatches=[]
    )


@pytest.fixture(scope="module")
def aborted_replay(tmp_path_factory: pytest.TempPathFactory) -> list[Any]:
    """The replay of an 8-second stub match whose last snapshot, at its end, failed to
    write: it ends with the game_over event after the snapshot at tick 150, then the
    aborted line at tick 160."""
    out = tmp_path_factory.mktemp("aborted")
    record_aborted(stubs(8), out, "snapshot", 160)
    return lines(out / "replay.jsonl")


def test_aborted_replay_verifies_its_tail(tmp_path: Path, aborted_replay: list[Any]) -> None:
    assert [line["type"] for line in aborted_replay[-3:]] == ["snapshot", "event", "aborted"]
    assert aborted_replay[-3]["tick"] == 150 and aborted_replay[-1]["tick"] == 160
    report = verify_replay(write(tmp_path / "replay.jsonl", aborted_replay))
    assert report == VerifyReport(
        ok=True, ticks=150, snapshots_checked=16, transcript_lines=None, mismatches=[]
    )


def aborted_line(change: Callable[[dict[str, Any]], Any]) -> Any:
    def damage(replay: list[Any]) -> list[Any]:
        change(replay[-1])
        return replay

    return damage


FAKE_EVENT = {"type": "event", "tick": 155, "event": {"type": "fake"}}

ABORTED_DAMAGES: dict[str, tuple[Any, str]] = {
    "tick before the last snapshot": (
        aborted_line(lambda line: line.update(tick=140)),
        "the aborted line at tick 140 comes after tick 150",
    ),
    "tick past the next snapshot": (
        aborted_line(lambda line: line.update(tick=170)),
        "no snapshot at tick 160, before the aborted line at tick 170",
    ),
    "tick not a number": (aborted_line(lambda line: line.update(tick="x")), "TypeError"),
    "reason not text": (aborted_line(lambda line: line.update(reason=1)), "reason is 1, not text"),
    "reason missing": (aborted_line(lambda line: line.pop("reason")), "KeyError: 'reason'"),
    "stats changed": (
        aborted_line(lambda line: line["seat_stats"][0].update(commands_rejected=5)),
        "the aborted line: seat 0's stats replay as",
    ),
    "trailing event dropped": (
        lambda replay: replay[:-2] + replay[-1:],
        "tick 160: event 0 replays as",
    ),
    "trailing event faked": (
        lambda replay: replay[:-1] + [FAKE_EVENT] + replay[-1:],
        "tick 160: event 1 replays as null",
    ),
    "cut at a snapshot, a fake event, and a fake aborted line": (
        lambda replay: (
            replay[: where(replay, "snapshot", 50) + 1]
            + [FAKE_EVENT, {"type": "aborted", "reason": 1, "tick": -5}]
        ),
        "aborted line",
    ),
}


@pytest.mark.parametrize("damage", ABORTED_DAMAGES)
def test_damaged_aborted_replay_fails(
    tmp_path: Path, aborted_replay: list[Any], damage: str
) -> None:
    harm, said = ABORTED_DAMAGES[damage]
    report = verify_replay(
        write(tmp_path / "replay.jsonl", harm(json.loads(json.dumps(aborted_replay))))
    )
    assert not report.ok
    assert len(report.mismatches) == 1
    assert said in report.mismatches[0], report.mismatches


FAR = 10**9

FAR_TICKS: dict[str, Any] = {
    "intact": lambda replay: replay,
    "commands": changed("commands", 0, lambda line: line.update(tick=FAR)),
    "snapshot": changed("snapshot", 50, lambda line: line.update(tick=FAR)),
    "aborted": lambda replay: replay[:-1] + [{**replay[-1], "type": "aborted", "tick": FAR}],
}


@pytest.mark.parametrize("damage", FAR_TICKS)
def test_no_line_plays_more_than_ten_ticks(
    tmp_path: Path, short_replay: list[Any], damage: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A line's tick is checked against the snapshot grid before the engine plays to
    it, so a corrupt tick fails at once rather than playing on to the time cap."""
    asked: list[int] = []

    class Counting:
        """An `Engine` that keeps the ticks each `advance` is asked to play."""

        def __init__(self, *args: Any, **kwargs: Any) -> None:
            self.engine = Engine(*args, **kwargs)

        def __getattr__(self, name: str) -> Any:
            return getattr(self.engine, name)

        def advance(self, ticks: int) -> int:
            asked.append(ticks)
            return self.engine.advance(ticks)

    monkeypatch.setattr("moba_env.replay.Engine", Counting)
    replay = FAR_TICKS[damage](json.loads(json.dumps(short_replay)))
    report = verify_replay(write(tmp_path / "replay.jsonl", replay))
    assert report.ok == (damage == "intact"), report.mismatches
    assert all(ticks <= 10 for ticks in asked)
    assert asked or damage != "intact"


def test_invalid_utf8_fails(tmp_path: Path, short_replay: list[Any]) -> None:
    path = write(tmp_path / "replay.jsonl", short_replay)
    path.write_bytes(path.read_bytes().replace(b'"stub"', b'"\xff"', 1))
    report = verify_replay(path)
    assert (report.ok, report.mismatches) == (False, ["line 1: not valid JSON"])
