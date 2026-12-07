"""The wire format: observations, commands, events, the command log, the catalog,
snapshots, and stats as plain Python data."""

from collections.abc import Iterator
from typing import Any

import pytest

from moba_env import Engine

OBSERVATION_KEYS = {
    "seat",
    "team",
    "role",
    "tick",
    "game_secs",
    "me",
    "allies",
    "enemies",
    "units",
    "structures",
    "objectives",
    "score",
    "announcements",
    "pings",
}

SELF_KEYS = {
    "id",
    "champion",
    "pos",
    "hp",
    "mana",
    "stats",
    "level",
    "xp",
    "skill_points",
    "ranks",
    "cooldowns_secs",
    "flash_cd_secs",
    "spell_cd_secs",
    "items",
    "gold",
    "ward_charges",
    "order",
    "statuses",
    "recall_secs_left",
    "respawn_secs",
    "nearest_landmark",
}

STATS_KEYS = {
    "max_hp",
    "hp_regen",
    "max_mana",
    "mana_regen",
    "ad",
    "ap",
    "armor",
    "mr",
    "attack_speed",
    "attack_range",
    "move_speed",
    "ability_haste",
}


def floats(value: object) -> Iterator[float]:
    """Every float in a wire value, however deeply nested."""
    if isinstance(value, float):
        yield value
    elif isinstance(value, dict):
        for v in value.values():
            yield from floats(v)
    elif isinstance(value, list):
        for v in value:
            yield from floats(v)


def significant_digits(x: float) -> int:
    mantissa = repr(x).split("e")[0].lstrip("-").replace(".", "")
    return len(mantissa.strip("0"))


STATUS_KEYS = {
    "slow": {"amount"},
    "root": set(),
    "stun": set(),
    "shield": {"amount"},
    "mods": {"mods"},
    "burn": {"dps"},
    "revealed": set(),
    "heal_over_time": {"per_sec"},
    "haste_buff": {"mods"},
    "fury_buff": {"burn_dps", "slow", "secs"},
    "titan_blessing": {"mods"},
    "empowered_attack": {"bonus", "slow", "slow_secs"},
}

EVENT_KEYS = {
    "champion_killed": {"victim", "killer", "assists"},
    "structure_destroyed": {"team", "kind", "by"},
    "objective_spawned": {"objective"},
    "objective_killed": {"objective", "team", "by"},
    "barracks_respawned": {"team", "lane"},
    "game_over": {"outcome"},
}

STRUCTURE_KIND_KEYS = {
    "tower": {"lane", "tier"},
    "core_tower": {"index"},
    "barracks": {"lane"},
    "core": set(),
}

UNIT_KIND_KEYS = {"minion": {"minion", "lane"}, "monster": {"monster"}, "ward": {"ward"}}


def played(ticks: int) -> Engine:
    """An all-bot seed 1 engine after `ticks` ticks."""
    engine = Engine(1, bot_seats=range(10))
    assert engine.advance(ticks) == ticks
    return engine


@pytest.fixture(scope="module")
def samples() -> list[dict[str, Any]]:
    """Seats 0 and 7 every 20 seconds of an all-bot match, to the end."""
    engine = Engine(1, bot_seats=range(10))
    observed = []
    while engine.outcome is None:
        engine.advance(400)
        observed += [engine.observe(0), engine.observe(7)]
    return observed


def keys_by_type(value: dict[str, Any]) -> tuple[str, set[str]]:
    return value["type"], set(value) - {"type"}


def test_observe_has_documented_keys() -> None:
    obs = Engine(1).observe(7)
    assert set(obs) == OBSERVATION_KEYS
    assert set(obs["me"]) == SELF_KEYS
    assert set(obs["me"]["stats"]) == STATS_KEYS
    assert (obs["seat"], obs["team"], obs["role"], obs["tick"]) == (7, "red", "mid", 0)
    me = obs["me"]
    assert me["champion"] == "vesper"
    assert me["order"] == {"type": "hold"}
    assert me["ranks"] == [0, 0, 0, 0]
    assert me["cooldowns_secs"] == [0.0, 0.0, 0.0, 0.0]
    assert me["items"] == [None] * 6
    assert me["recall_secs_left"] is None and me["respawn_secs"] is None
    assert me["nearest_landmark"] == "red fountain"
    assert isinstance(me["id"], int)
    assert [type(c) for c in me["pos"]] == [float, float]
    assert [a["seat"] for a in obs["allies"]] == [5, 6, 8, 9]
    assert len(obs["structures"]) == 30
    assert [o["objective"] for o in obs["objectives"]] == ["ember", "titan"]
    assert set(obs["score"]) == {"teams", "titan_blessing_secs"}
    assert obs["score"]["teams"] == [
        {"kills": 0, "structures_destroyed": 0, "ember_stacks": 0},
        {"kills": 0, "structures_destroyed": 0, "ember_stacks": 0},
    ]


def test_observation_follows_the_wire_rule(samples: list[dict[str, Any]]) -> None:
    """Data-carrying enums are dicts tagged by "type", their payloads named."""
    unit_kinds, statuses, events = set(), set(), set()
    for obs in samples:
        for structure in obs["structures"]:
            kind, keys = keys_by_type(structure["kind"])
            assert keys == STRUCTURE_KIND_KEYS[kind]
        for unit in obs["units"]:
            assert set(unit) == {"id", "team", "kind", "pos", "hp", "max_hp"}
            kind, keys = keys_by_type(unit["kind"])
            assert keys == UNIT_KIND_KEYS[kind]
            assert (unit["team"] is None) == (kind == "monster")
            unit_kinds.add(kind)
        champions = [obs["me"], *obs["enemies"]]
        for status in (s for c in champions for s in c["statuses"]):
            assert set(status) == {"kind", "secs_left"}
            kind, keys = keys_by_type(status["kind"])
            assert keys == STATUS_KEYS[kind]
            if "mods" in keys:
                assert set(status["kind"]["mods"]["flat"]) == STATS_KEYS
            statuses.add(kind)
        for announcement in obs["announcements"]:
            assert set(announcement) == {"tick", "event"}
            kind, keys = keys_by_type(announcement["event"])
            assert keys == EVENT_KEYS[kind]
            events.add(kind)
        for item in obs["me"]["items"]:
            assert item is None or set(item) == {"item", "count"}
    assert unit_kinds == set(UNIT_KIND_KEYS)
    assert {"slow", "shield", "mods", "empowered_attack"} <= statuses
    assert {"champion_killed", "structure_destroyed", "objective_killed"} <= events


def test_observation_floats_are_short_decimals(samples: list[dict[str, Any]]) -> None:
    """Each engine f32 reads as its shortest decimal: 0.05, never 0.05000000074505806."""
    seen = 0
    for obs in samples:
        for x in floats(obs):
            assert significant_digits(x) <= 9, x
            seen += 1
    assert seen > 10_000


@pytest.mark.parametrize("ticks", [0, 1, 7, 1234, 20 * 60 * 20 + 3])
def test_observation_game_secs_is_engine_game_secs(ticks: int) -> None:
    engine = Engine(1)
    assert engine.advance(ticks) == ticks
    obs = engine.observe(3)
    assert obs["game_secs"] == engine.game_secs == ticks / 20
    assert obs["tick"] == ticks


def test_observe_works_for_bot_seats() -> None:
    engine = Engine(1, bot_seats=[4])
    assert engine.observe(4)["seat"] == 4


def test_observe_since_filters_announcements() -> None:
    engine = played(20 * 60 * 20)
    everything = engine.observe(2)["announcements"]
    later = engine.observe(2, since=15_000)["announcements"]
    assert later == [a for a in everything if a["tick"] >= 15_000]
    assert 0 < len(later) < len(everything)


@pytest.mark.parametrize(
    ("kwargs", "name"),
    [
        ({"seat": 10}, "seat"),
        ({"seat": -1}, "seat"),
        ({"seat": 2**64}, "seat"),
        ({"seat": 0, "since": -1}, "since"),
        ({"seat": 0, "since": 2**32}, "since"),
    ],
)
def test_observe_out_of_range_raises(kwargs: dict[str, Any], name: str) -> None:
    with pytest.raises(ValueError, match=name):
        Engine(1).observe(**kwargs)
