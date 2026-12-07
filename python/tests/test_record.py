"""Match outputs: the files `FileRecorder` writes as a match is played."""

import asyncio
import json
import tomllib
from pathlib import Path
from typing import Any

import pytest

from moba_env import Engine, __version__
from moba_env.llm.adapter import Completion, Messages
from moba_env.llm.config import parse_config
from moba_env.llm.record import FileRecorder
from moba_env.llm.runner import run_match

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
    "usage",
    "latency_s",
    "attempts",
    "error",
    "timed_out",
    "decision",
    "issued",
}


def mixed(max_game_secs: int = 60) -> str:
    """A config with Blue's stub seats playing `REPLIES` and Red's seats bots."""
    text = f'seed = 1\nmax_game_secs = {max_game_secs}\n[teams.red]\nkind = "bot"\n'
    text += '[teams.blue]\nkind = "stub"\nresponse = "{}"\n'
    for role, reply in REPLIES.items():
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
    record(mixed(), tmp_path)
    replay = lines(tmp_path / "replay.jsonl")
    catalog = Engine(1).catalog()
    assert replay[0] == {
        "type": "header",
        "format": 1,
        "seed": 1,
        "max_game_secs": 60,
        "map_version": catalog["map_version"],
        "balance_version": catalog["balance_version"],
        "engine_version": __version__,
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
        "completion_tokens": 20,
        "reasoning_tokens": None,
    }
    assert (first["latency_s"], first["attempts"], first["error"], first["timed_out"]) == (
        0.25,
        1,
        None,
        False,
    )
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
    file parses line by line, and `result.json` and the replay say it was aborted."""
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
    for n in range(10):
        assert len(lines(tmp_path / "transcripts" / f"seat-{n}.jsonl")) == 2
    replay = lines(tmp_path / "replay.jsonl")
    assert replay[-1] == {"type": "aborted", "reason": "RuntimeError: boom", "tick": 160}
    assert [line["tick"] for line in replay if line["type"] == "snapshot"] == list(
        range(0, 161, 10)
    )
    assert sorted(p.name for p in tmp_path.iterdir()) == [
        "config.toml",
        "replay.jsonl",
        "result.json",
        "transcripts",
    ]
