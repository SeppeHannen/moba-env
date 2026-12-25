"""The wire format: observations, commands, events, the command log, the catalog,
snapshots, and stats as plain Python data."""

import json
import math
from collections.abc import Iterator
from typing import Any

import pytest

from moba_env import Engine
from moba_env._core import RULES_VERSION, canonical_command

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
    """Seats 0 and 7 every four seconds of an all-bot match, to the end."""
    engine = Engine(1, bot_seats=range(10))
    observed = []
    while engine.outcome is None:
        engine.advance(80)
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


REJECTS = {
    "dead",
    "disabled",
    "invalid_target",
    "not_visible",
    "out_of_range",
    "on_cooldown",
    "not_enough_mana",
    "not_learned",
    "no_skill_point",
    "cannot_level_yet",
    "not_enough_gold",
    "not_in_shop",
    "inventory_full",
    "not_owned",
    "no_charges",
    "not_available",
    "invalid_point",
}

COMMAND_TYPES = {
    "hold",
    "move_to",
    "attack_unit",
    "attack_move",
    "farm",
    "push",
    "clear_camp",
    "take_objective",
    "follow",
    "retreat",
    "cast",
    "flash",
    "smite",
    "heal",
    "recall",
    "buy",
    "sell",
    "use_potion",
    "level_up",
    "place_ward",
    "ping",
}

EVERY_COMMAND: list[dict[str, Any]] = [
    {"type": "hold"},
    {"type": "move_to", "point": [1000.0, 1000.0]},
    {"type": "attack_unit", "target": 12345},
    {"type": "attack_unit", "target": 12345, "cast": ["Q", "E"]},
    {"type": "attack_move", "point": (2000, 2000)},
    {"type": "farm", "lane": "top"},
    {"type": "push", "lane": "mid"},
    {"type": "clear_camp", "camp": "blue haste camp"},
    {"type": "take_objective", "objective": "titan"},
    {"type": "follow", "ally": 1},
    {"type": "retreat"},
    {"type": "cast", "ability": "Q"},
    {"type": "cast", "ability": "W", "unit": 7},
    {"type": "cast", "ability": "E", "point": [1500.0, 1500.5]},
    {"type": "flash", "point": [1200.0, 1200.0]},
    {"type": "smite", "target": 7},
    {"type": "heal"},
    {"type": "recall"},
    {"type": "buy", "item": "health_potion"},
    {"type": "sell", "item": "health_potion"},
    {"type": "use_potion"},
    {"type": "level_up", "ability": "Q"},
    {"type": "place_ward", "point": [1000.0, 1000.0], "kind": "stealth"},
    {"type": "place_ward", "point": [1000.0, 1000.0], "kind": "sentry"},
    {"type": "ping", "point": [6000.0, 6000.0], "kind": "on_my_way"},
]

POINT_COMMANDS: list[dict[str, Any]] = [c for c in EVERY_COMMAND if "point" in c]


def first_enemy_minion(engine: Engine, seat: int) -> dict[str, Any]:
    """Plays on until `seat`'s team sees an enemy minion, and returns its view."""
    team = engine.observe(seat)["team"]
    while engine.tick < 3000:
        for unit in engine.observe(seat)["units"]:
            if unit["kind"]["type"] == "minion" and unit["team"] != team:
                return unit
        engine.advance(20)
    raise AssertionError("no enemy minion in sight by tick 3000")


def distance(a: list[float], b: list[float]) -> float:
    return float(((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2) ** 0.5)


def test_observed_ids_round_trip() -> None:
    engine = Engine(1)
    minion = first_enemy_minion(engine, 2)
    command = {"type": "attack_unit", "target": minion["id"]}
    assert engine.issue(2, command) is None
    me = engine.observe(2)["me"]
    assert me["order"] == {"type": "attack_unit", "target": minion["id"], "cast": []}
    before = distance(me["pos"], minion["pos"])
    engine.advance(20)
    assert distance(engine.observe(2)["me"]["pos"], minion["pos"]) < before
    # The id is Blue's: Red's ids are its own, so it names nothing Red sees.
    assert engine.issue(7, command) == "not_visible"


def test_every_command_type_parses() -> None:
    assert {c["type"] for c in EVERY_COMMAND} == COMMAND_TYPES
    results = []
    for command in EVERY_COMMAND:
        result = Engine(1).issue(0, command)
        assert result is None or result in REJECTS, (command, result)
        results.append(result)
    assert None in results and set(results) - {None}


def test_issue_reads_a_standing_order_back_as_issued() -> None:
    engine = Engine(1)
    for order in [
        {"type": "move_to", "point": [1234.5, 0.1]},
        {"type": "clear_camp", "camp": "red golem camp"},
        {"type": "follow", "ally": 3},
        {"type": "farm", "lane": "bot"},
        {"type": "take_objective", "objective": "ember"},
    ]:
        if order["type"] == "take_objective":
            engine.advance(6000)  # The Ember spawns at 5:00.
        assert engine.issue(0, order) is None, order
        assert engine.observe(0)["me"]["order"] == order


@pytest.mark.parametrize("seat", [10, -1])
def test_bad_seat_raises_value_error(seat: int) -> None:
    engine = Engine(1)
    with pytest.raises(ValueError, match="seat"):
        engine.observe(seat)
    with pytest.raises(ValueError, match="seat"):
        engine.issue(seat, {"type": "hold"})


def test_issue_to_a_bot_seat_raises() -> None:
    engine = Engine(1, bot_seats=[3])
    with pytest.raises(ValueError, match="seat 3 is played by a bot"):
        engine.issue(3, {"type": "hold"})
    assert engine.issue(2, {"type": "hold"}) is None


MALFORMED_COMMANDS: list[tuple[dict[Any, Any], str]] = [
    ({"type": "fly"}, 'unknown command type "fly"'),
    ({"point": [1, 2]}, 'missing key "type"'),
    ({"type": 3}, "type must be a string, got int"),
    ({"type": "move_to"}, 'move_to: missing key "point"'),
    ({"type": "hold", "speed": 2}, 'hold: unknown key "speed"'),
    # An unknown key is named before a missing one: it is likely that key misspelled.
    ({"type": "move_to", "pos": [1, 2]}, 'move_to: unknown key "pos"'),
    ({"type": "place_ward", "kind": "sentry", "pt": [1, 2]}, 'place_ward: unknown key "pt"'),
    ({"type": "fly", "pos": [1, 2]}, 'unknown command type "fly"'),
    ({"type": "move_to", "point": [1, 2], 5: 1}, "command keys must be strings, got int"),
    (
        {"type": "cast", "ability": "Q", "unit": 3, "point": [1, 2]},
        'cast: give "unit" or "point", not both',
    ),
    ({"type": "farm", "lane": 1}, 'farm: lane must be "top", "mid", or "bot", got int'),
    (
        {"type": "push", "lane": "jungle"},
        'push: lane must be "top", "mid", or "bot", got "jungle"',
    ),
    ({"type": "follow", "ally": 10}, "follow: ally must be from 0 to 9, got 10"),
    ({"type": "follow", "ally": "1"}, "follow: ally must be an int, got str"),
    ({"type": "smite", "target": True}, "smite: target must be an int, got bool"),
    ({"type": "smite", "target": -1}, "smite: target must be from 0 to 4294967295, got -1"),
    ({"type": "smite", "target": 2**32}, "smite: target must be from 0 to 4294967295"),
    ({"type": "move_to", "point": [1, 2, 3]}, "move_to: point must be [x, y]"),
    ({"type": "move_to", "point": "1, 2"}, "move_to: point must be [x, y]"),
    ({"type": "move_to", "point": [1, True]}, "move_to: point must be [x, y]"),
    ({"type": "move_to", "point": [1, "2"]}, "move_to: point must be [x, y]"),
    ({"type": "move_to", "point": [1, 10**400]}, "move_to: point must be [x, y]"),
    (
        {"type": "attack_unit", "target": 1, "cast": ["Q", "q"]},
        'attack_unit: cast[1] must be "Q", "W", "E", or "R", got "q"',
    ),
    (
        {"type": "attack_unit", "target": 1, "cast": "Q"},
        "attack_unit: cast must be a list of abilities",
    ),
    ({"type": "buy", "item": "sword"}, "buy: item must be one of the 36 item ids, such as"),
    (
        {"type": "clear_camp", "camp": "blue fountain"},
        'clear_camp: camp must be a camp name such as "blue haste camp", got "blue fountain"',
    ),
    ({"type": "place_ward", "point": [1, 2]}, 'place_ward: missing key "kind"'),
    (
        {"type": "ping", "point": [1, 2], "kind": "help"},
        'ping: kind must be "danger", "on_my_way", "assist", or "objective", got "help"',
    ),
    (
        {"type": "take_objective", "objective": "baron"},
        'take_objective: objective must be "ember" or "titan", got "baron"',
    ),
]


@pytest.mark.parametrize(("command", "message"), MALFORMED_COMMANDS)
def test_malformed_commands_raise(command: dict[Any, Any], message: str) -> None:
    engine = Engine(1)
    with pytest.raises(ValueError) as raised:
        engine.issue(0, command)
    assert str(raised.value).startswith(message), str(raised.value)
    assert engine.observe(0)["me"]["order"] == {"type": "hold"}


def test_long_strings_are_cut_in_messages() -> None:
    with pytest.raises(ValueError) as raised:
        Engine(1).issue(0, {"type": "x" * 10_000})
    assert len(str(raised.value)) < 100


@pytest.mark.parametrize("command", [None, [("type", "hold")], "hold", 3])
def test_command_that_is_not_a_dict_raises_type_error(command: Any) -> None:
    with pytest.raises(TypeError, match="a command must be a dict"):
        Engine(1).issue(0, command)


@pytest.mark.parametrize("bad", [float("nan"), float("inf"), float("-inf"), 1e39])
@pytest.mark.parametrize("command", POINT_COMMANDS, ids=lambda c: str(c["type"]))
def test_non_finite_point_raises(command: dict[str, Any], bad: float) -> None:
    """1e39 is finite in Python but beyond every 32-bit float, so it is infinite too."""
    for point in ([bad, 100.0], [100.0, bad]):
        with pytest.raises(ValueError, match="point"):
            Engine(1).issue(0, {**command, "point": point})


@pytest.mark.parametrize("point", [[3e38, -3e38], [-1e30, 1e30], [0.0, 3.4e38]])
@pytest.mark.parametrize("command", POINT_COMMANDS, ids=lambda c: str(c["type"]))
def test_extreme_points_never_panic(command: dict[str, Any], point: list[float]) -> None:
    engine = Engine(1)
    result = engine.issue(0, {**command, "point": point})
    assert result is None or result in REJECTS
    assert engine.advance(40) == 40


def test_rejects_are_snake_case() -> None:
    engine = Engine(1)
    assert engine.issue(0, {"type": "buy", "item": "warcleaver"}) == "not_enough_gold"
    assert engine.issue(0, {"type": "level_up", "ability": "R"}) == "cannot_level_yet"
    assert engine.issue(0, {"type": "smite", "target": 1}) == "not_available"


LOG_KEYS = {"tick", "seat", "source", "command", "result"}


def test_events_since_index() -> None:
    engine = played(20 * 60 * 20)
    events = engine.events()
    assert len(events) > 5
    assert all(set(e) == {"tick", "event"} for e in events)
    assert [e["tick"] for e in events] == sorted(e["tick"] for e in events)
    for index in (0, 3, len(events) - 1, len(events), len(events) + 10, 2**64 - 1):
        assert engine.events(index) == events[index:]
    # Every event is an announcement, which both teams see.
    assert engine.observe(0)["announcements"] == events == engine.observe(9)["announcements"]


@pytest.mark.parametrize("index", [-1, 2**64])
def test_events_out_of_range_index_raises(index: int) -> None:
    with pytest.raises(ValueError, match="since_index"):
        Engine(1).events(index)


def test_command_log_includes_bots() -> None:
    engine = Engine(1, bot_seats=[5, 6])
    assert engine.issue(0, {"type": "push", "lane": "top"}) is None
    assert engine.issue(1, {"type": "level_up", "ability": "Q"}, source="auto_level") is None
    assert engine.advance(30) == 30
    log = engine.drain_command_log()
    assert all(set(entry) == LOG_KEYS for entry in log)
    assert log[:2] == [
        {
            "tick": 0,
            "seat": 0,
            "source": "agent",
            "command": {"type": "push", "lane": "top"},
            "result": None,
        },
        {
            "tick": 0,
            "seat": 1,
            "source": "auto_level",
            "command": {"type": "level_up", "ability": "Q"},
            "result": None,
        },
    ]
    bots = log[2:]
    assert {entry["seat"] for entry in bots} == {5, 6}
    assert all(entry["source"] == "bot" for entry in bots)
    assert all(entry["result"] is None or entry["result"] in REJECTS for entry in bots)
    assert [entry["tick"] for entry in bots] == sorted(entry["tick"] for entry in bots)
    assert engine.drain_command_log() == []


def test_command_log_records_rejects_and_the_canonical_command() -> None:
    engine = Engine(1)
    assert engine.issue(0, {"type": "buy", "item": "warcleaver"}) == "not_enough_gold"
    assert engine.issue(0, {"type": "attack_move", "point": (2000, 1500.25)}) is None
    assert engine.issue(0, {"type": "attack_unit", "target": 5}) == "not_visible"
    assert engine.issue(0, {"type": "cast", "ability": "Q"}) == "not_learned"
    with pytest.raises(ValueError):
        engine.issue(0, {"type": "buy", "item": "sword"})
    log = engine.drain_command_log()
    assert [(e["command"], e["result"]) for e in log] == [
        ({"type": "buy", "item": "warcleaver"}, "not_enough_gold"),
        ({"type": "attack_move", "point": [2000.0, 1500.25]}, None),
        ({"type": "attack_unit", "target": 5, "cast": []}, "not_visible"),
        ({"type": "cast", "ability": "Q"}, "not_learned"),
    ]


# Commands as a model may write them, each with the command the engine logs for it.
CANONICAL_COMMANDS: list[tuple[dict[str, Any], dict[str, Any]]] = [
    (
        {"type": "move_to", "point": [5333.3333, 4666.6667]},
        {"type": "move_to", "point": [5333.3335, 4666.6665]},
    ),
    (
        {"type": "attack_move", "point": (16777217, 33554435)},
        {"type": "attack_move", "point": [16777216.0, 33554436.0]},
    ),
    (
        {"type": "cast", "ability": "E", "point": [0.1, 1e-7]},
        {"type": "cast", "ability": "E", "point": [0.1, 1e-7]},
    ),
    ({"type": "attack_unit", "target": 5}, {"type": "attack_unit", "target": 5, "cast": []}),
    (
        {"type": "attack_unit", "target": 5, "cast": ("Q",)},
        {"type": "attack_unit", "target": 5, "cast": ["Q"]},
    ),
]


@pytest.mark.parametrize("command", EVERY_COMMAND + [c for c, _ in CANONICAL_COMMANDS])
def test_canonical_command_is_the_command_the_log_holds(command: dict[str, Any]) -> None:
    engine = Engine(1)
    engine.issue(0, command)
    [entry] = engine.drain_command_log()
    assert canonical_command(command) == entry["command"]


@pytest.mark.parametrize(("command", "canonical"), CANONICAL_COMMANDS)
def test_canonical_command_rounds_points_to_the_engine_s_floats(
    command: dict[str, Any], canonical: dict[str, Any]
) -> None:
    assert canonical_command(command) == canonical


@pytest.mark.parametrize(("command", "message"), MALFORMED_COMMANDS)
def test_canonical_command_raises_as_issue_does(command: dict[Any, Any], message: str) -> None:
    with pytest.raises(ValueError) as raised:
        canonical_command(command)
    assert str(raised.value).startswith(message), str(raised.value)


@pytest.mark.parametrize("command", [None, [("type", "hold")], "hold", 3])
def test_canonical_command_of_a_non_dict_raises_type_error(command: Any) -> None:
    with pytest.raises(TypeError, match="a command must be a dict"):
        canonical_command(command)


@pytest.mark.parametrize(
    "point", [[3e38, -3e38], [float("nan"), 0], [1e39, 0], [2**200, 0], [-(2**64), 0]]
)
@pytest.mark.parametrize("command", POINT_COMMANDS, ids=lambda c: str(c["type"]))
def test_canonical_command_never_panics_on_extreme_points(
    command: dict[str, Any], point: list[float]
) -> None:
    try:
        canonical = canonical_command({**command, "point": point})
    except ValueError as e:
        assert "point" in str(e)
    else:
        assert all(isinstance(x, float) and math.isfinite(x) for x in canonical["point"])


def test_source_must_be_a_string() -> None:
    with pytest.raises(TypeError):
        Engine(1).issue(0, {"type": "hold"}, source=3)


def test_command_log_replays() -> None:
    """A fresh engine without bots, issuing the log at its ticks, plays the same match."""
    original = Engine(7, bot_seats=[1, 2, 3, 4, 5, 6, 7, 8, 9])
    log: list[dict[str, Any]] = []
    while original.tick < 3000:
        point = [1000.0 + original.tick / 3, 2000.123 + original.tick / 7]
        original.issue(0, {"type": "move_to", "point": point})
        original.issue(0, {"type": "level_up", "ability": "W"}, source="auto_level")
        original.advance(97)
        log += original.drain_command_log()
    assert {e["source"] for e in log} == {"agent", "auto_level", "bot"}

    replay = Engine(7)
    for tick in range(original.tick):
        for entry in (e for e in log if e["tick"] == tick):
            result = replay.issue(entry["seat"], entry["command"], source=entry["source"])
            assert result == entry["result"], entry
        replay.advance(1)
    assert replay.state_hash() == original.state_hash()
    assert replay.drain_command_log() == log


@pytest.mark.parametrize("command", EVERY_COMMAND, ids=lambda c: c["type"])
def test_every_command_type_replays_from_its_log(command: dict[str, Any]) -> None:
    """A command's log entry, through JSON as a replay file holds it, issued again on a
    fresh engine under its source logs the same command with the same result."""
    engine = Engine(1)
    engine.issue(0, command, source="replay-test")
    [entry] = json.loads(json.dumps(engine.drain_command_log()))
    replay = Engine(1)
    replay.issue(entry["seat"], entry["command"], source=entry["source"])
    assert replay.drain_command_log() == [entry]


CATALOG_KEYS = {
    "rules_version",
    "balance_version",
    "map_version",
    "ticks_per_sec",
    "map_size",
    "max_game_secs",
    "seats",
    "landmarks",
    "landmark_aliases",
    "camps",
    "objectives",
    "fountains",
    "champions",
    "summoners",
    "items",
    "rules",
}


def test_catalog_lists_everything() -> None:
    catalog = Engine(1).catalog()
    assert set(catalog) == CATALOG_KEYS
    assert (catalog["ticks_per_sec"], catalog["map_size"], catalog["map_version"]) == (
        20,
        12000.0,
        2,
    )
    assert isinstance(catalog["balance_version"], int)
    assert catalog["rules_version"] == RULES_VERSION >= 1
    assert catalog["seats"][0] == {"seat": 0, "team": "blue", "role": "top", "champion": "gravel"}
    assert catalog["seats"][9] == {
        "seat": 9,
        "team": "red",
        "role": "support",
        "champion": "mender",
    }
    abilities = [a for c in catalog["champions"] for a in c["abilities"]]
    assert len(abilities) == 20
    assert all(a["text"] for a in abilities)
    assert len(catalog["items"]) == 36
    assert len({i["id"] for i in catalog["items"]}) == 36
    assert len(catalog["camps"]) == 12
    landmarks = {lm["name"]: lm["pos"] for lm in catalog["landmarks"]}
    assert all(camp["name"] in landmarks for camp in catalog["camps"])
    assert catalog["landmark_aliases"] == {"mid lane": "map center"}
    assert "map center" in landmarks


def test_catalog_champions() -> None:
    champions = Engine(1).catalog()["champions"]
    assert [(c["name"], c["role"], c["summoner"]) for c in champions] == [
        ("gravel", "top", "heal"),
        ("thorn", "jungle", "smite"),
        ("vesper", "mid", "heal"),
        ("quill", "bot", "heal"),
        ("mender", "support", "heal"),
    ]
    for champion in champions:
        assert set(champion) == {
            "name",
            "role",
            "ranged",
            "base",
            "growth",
            "level_order",
            "abilities",
            "summoner",
        }
        assert set(champion["base"]) == set(champion["growth"]) == STATS_KEYS
        assert len(champion["level_order"]) == 18
        assert set(champion["level_order"]) == {"Q", "W", "E", "R"}
        assert [a["slot"] for a in champion["abilities"]] == ["Q", "W", "E", "R"]
        for ability in champion["abilities"]:
            assert set(ability) == {
                "slot",
                "name",
                "targeting",
                "range",
                "cooldown",
                "mana",
                "text",
            }
            ranks = 3 if ability["slot"] == "R" else 5
            assert len(ability["cooldown"]) == len(ability["mana"]) == ranks
            assert ability["targeting"] in {
                "self_cast",
                "enemy_unit",
                "enemy_champion",
                "ally_champion",
                "other_ally_champion",
                "point",
            }
            assert ability["text"].startswith(f"{ability['name']} ({ability['slot']})")


SPELL_COMMANDS = {"smite": {"type": "smite", "target": 7}, "heal": {"type": "heal"}}


def test_every_seat_holds_its_catalog_summoner() -> None:
    """The catalog's summoner is the one the engine lets the seat cast; the other is not."""
    engine = Engine(1)
    catalog = engine.catalog()
    summoner = {c["role"]: c["summoner"] for c in catalog["champions"]}
    for seat in catalog["seats"]:
        held = summoner[seat["role"]]
        for spell, command in SPELL_COMMANDS.items():
            result = engine.issue(seat["seat"], command)
            assert (result != "not_available") == (spell == held), (seat, spell, result)


def test_catalog_map_and_shop() -> None:
    catalog = Engine(1).catalog()
    landmarks = {lm["name"]: lm["pos"] for lm in catalog["landmarks"]}
    assert [(f["team"], f["pos"]) for f in catalog["fountains"]] == [
        ("blue", landmarks["blue fountain"]),
        ("red", landmarks["red fountain"]),
    ]
    assert [o["name"] for o in catalog["objectives"]] == ["ember", "titan"]
    for camp in catalog["camps"]:
        assert set(camp) == {"name", "kind", "side", "pos"}
        assert camp["pos"] == landmarks[camp["name"]]
        assert camp["name"] == f"{camp['side']} {camp['kind']} camp"
    assert [s["name"] for s in catalog["summoners"]] == ["flash", "smite", "heal"]
    assert all(s["text"] and s["cooldown"] > 0 for s in catalog["summoners"])
    for item in catalog["items"]:
        assert set(item) == {"id", "name", "cost", "max_stack", "mods", "components"}
        assert set(item["mods"]["flat"]) == STATS_KEYS
    potion = next(i for i in catalog["items"] if i["id"] == "health_potion")
    assert potion["name"] == "Health Potion" and potion["max_stack"] > 1
    assert all(significant_digits(x) <= 9 for x in floats(catalog))


def test_catalog_rules() -> None:
    """The numbers the rules quote, grouped as Balance groups them; the time cap is this
    match's own."""
    catalog = Engine(1, max_game_secs=1530).catalog()
    assert catalog["max_game_secs"] == 1530
    rules = catalog["rules"]
    assert set(rules) == {
        "combat",
        "levels",
        "structures",
        "minions",
        "economy",
        "shop",
        "vision",
        "jungle",
        "controller",
    }
    assert rules["combat"] == {"resist_scale": 100.0, "haste_scale": 100.0}
    levels = rules["levels"]
    assert levels["max_level"] == 18
    assert levels["rank_levels"] == [[1, 3, 5, 7, 9]] * 3 + [[6, 11, 16]]
    assert len(levels["xp_to_next"]) == 17
    assert levels["xp_to_next"][:2] == [420.0, 460.0]
    assert rules["economy"]["minion_gold"] == {
        "caster": 16.0,
        "melee": 26.0,
        "siege": 75.0,
        "super": 80.0,
    }
    assert (rules["structures"]["tower_range"], rules["structures"]["fountain_radius"]) == (
        775.0,
        600.0,
    )
    assert rules["shop"]["item_slots"] == 6
    assert all(
        isinstance(x, int | float)
        for group in rules.values()
        for x in group.values()
        if not isinstance(x, list | dict)
    )


def test_catalog_names_are_command_names() -> None:
    """Every camp, item, and seat the catalog names is one a command accepts."""
    engine = Engine(1)
    catalog = engine.catalog()
    for camp in catalog["camps"]:
        assert engine.issue(0, {"type": "clear_camp", "camp": camp["name"]}) is None
    for item in catalog["items"]:
        assert engine.issue(0, {"type": "buy", "item": item["id"]}) in (None, *REJECTS)
    for seat in catalog["seats"][1:5]:
        assert engine.issue(0, {"type": "follow", "ally": seat["seat"]}) is None


SNAPSHOT_KIND_KEYS = {
    "champion": {"seat", "champion", "level"},
    "minion": {"minion", "lane"},
    "structure": {"structure"},
    "monster": {"monster"},
    "ward": {"ward", "owner"},
}

TEAM_STATS_KEYS = {
    "gold_earned",
    "xp",
    "kills",
    "structures_destroyed",
    "ember_stacks",
    "titans",
}

SEAT_STATS_KEYS = {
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
}


@pytest.fixture(scope="module")
def finished() -> Engine:
    """A whole all-bot seed 1 match."""
    engine = Engine(1, bot_seats=range(10))
    while engine.outcome is None:
        engine.advance(10_000)
    return engine


def test_snapshot_hash_matches_state_hash() -> None:
    engine = Engine(1, bot_seats=range(10))
    for _ in range(5):
        snapshot = engine.snapshot()
        assert snapshot["hash"] == engine.state_hash()
        assert (snapshot["tick"], snapshot["game_secs"]) == (engine.tick, engine.game_secs)
        engine.advance(1237)


def test_snapshot_has_every_unit_rounded() -> None:
    snapshot = played(9000).snapshot()
    assert set(snapshot) == {"tick", "game_secs", "hash", "units", "teams", "objectives"}
    kinds = set()
    for unit in snapshot["units"]:
        assert set(unit) - SNAPSHOT_KIND_KEYS[unit["kind"]] == {
            "id",
            "kind",
            "team",
            "pos",
            "hp",
            "max_hp",
            "alive",
        }
        for x in (*unit["pos"], unit["hp"], unit["max_hp"]):
            assert x == round(x, 1), unit
        kinds.add(unit["kind"])
    assert kinds == set(SNAPSHOT_KIND_KEYS)
    ids = [unit["id"] for unit in snapshot["units"]]
    assert ids == sorted(ids) and len(set(ids)) == len(ids)
    # Internal ids: the 30 structures come first, then the champions in seat order.
    champions = [u for u in snapshot["units"] if u["kind"] == "champion"]
    assert [(c["id"], c["seat"]) for c in champions] == [(30 + s, s) for s in range(10)]
    assert champions[0]["champion"] == "gravel"
    structure = next(u for u in snapshot["units"] if u["kind"] == "structure")
    assert structure["structure"] == {"type": "tower", "lane": "top", "tier": "outer"}
    ward = next(u for u in snapshot["units"] if u["kind"] == "ward")
    assert ward["ward"] in ("stealth", "sentry") and ward["owner"] in range(10)
    assert [o["objective"] for o in snapshot["objectives"]] == ["ember", "titan"]


def test_snapshot_teams_are_team_stats(finished: Engine) -> None:
    assert finished.snapshot()["teams"] == finished.team_stats()


def test_team_stats(finished: Engine) -> None:
    teams = finished.team_stats()
    assert len(teams) == 2 and all(set(t) == TEAM_STATS_KEYS for t in teams)
    score = finished.observe(0)["score"]["teams"]
    for team, scored in zip(teams, score, strict=True):
        for key in ("kills", "structures_destroyed", "ember_stacks"):
            assert team[key] == scored[key]
        assert team["gold_earned"] > 0 and team["xp"] > 0
    titans = [
        e["event"]["team"]
        for e in finished.events()
        if e["event"]["type"] == "objective_killed" and e["event"]["objective"] == "titan"
    ]
    assert [t["titans"] for t in teams] == [titans.count("blue"), titans.count("red")]
    winner = finished.outcome
    assert winner is not None
    blue_won = winner["winner"] == "blue"
    assert teams[0 if blue_won else 1]["structures_destroyed"] > 0


@pytest.mark.parametrize("ticks", [3000, None], ids=["5 min", "game over"])
def test_team_xp_is_every_level_gained_and_the_progress_to_the_next(
    finished: Engine, ticks: int | None
) -> None:
    """Experience spent on a level up still counts: a team of level 18 champions, whose
    progress to the next level is 0, has earned the most."""
    engine = finished if ticks is None else played(ticks)
    xp_to_next = engine.catalog()["rules"]["levels"]["xp_to_next"]
    for t, team in enumerate(engine.team_stats()):
        mes = [engine.observe(seat)["me"] for seat in range(5 * t, 5 * t + 5)]
        earned = sum(sum(xp_to_next[: me["level"] - 1]) + me["xp"] for me in mes)
        assert team["xp"] == pytest.approx(earned, rel=1e-6)


def test_seat_stats(finished: Engine) -> None:
    seats = finished.seat_stats()
    assert len(seats) == 10 and all(set(s) == SEAT_STATS_KEYS for s in seats)
    teams = finished.team_stats()
    for t, team in enumerate(teams):
        assert sum(s["kills"] for s in seats[5 * t : 5 * t + 5]) <= team["kills"]
    credited = [
        e["event"]["by"]
        for e in finished.events()
        if e["event"]["type"] == "objective_killed" and e["event"]["by"] is not None
    ]
    assert [s["objectives"] for s in seats] == [credited.count(seat) for seat in range(10)]
    assert all(s["commands_issued"] > s["commands_rejected"] >= 0 for s in seats)
    assert all(isinstance(s["damage_to_champions"], float) for s in seats)


def test_seat_stats_count_every_command() -> None:
    engine = Engine(1, bot_seats=[5])
    assert engine.issue(0, {"type": "buy", "item": "warcleaver"}) == "not_enough_gold"
    assert engine.issue(0, {"type": "hold"}) is None
    with pytest.raises(ValueError):
        engine.issue(0, {"type": "hold", "x": 1})
    engine.advance(100)
    log = engine.drain_command_log()
    stats = engine.seat_stats()
    assert (stats[0]["commands_issued"], stats[0]["commands_rejected"]) == (2, 1)
    bot = [e for e in log if e["seat"] == 5]
    assert stats[5]["commands_issued"] == len(bot) > 0
    assert stats[5]["commands_rejected"] == sum(e["result"] is not None for e in bot)
    assert all(s["commands_issued"] == 0 for i, s in enumerate(stats) if i not in (0, 5))


def test_every_output_is_plain_json(samples: list[dict[str, Any]], finished: Engine) -> None:
    """Lists and never tuples, string keys, finite floats: each output survives JSON as is."""
    log = played(2000).drain_command_log()
    outputs = [
        *samples,
        log,
        finished.events(),
        finished.outcome,
        finished.catalog(),
        finished.snapshot(),
        finished.team_stats(),
        finished.seat_stats(),
    ]
    for output in outputs:
        assert json.loads(json.dumps(output, allow_nan=False)) == output
