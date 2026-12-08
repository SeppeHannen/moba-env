"""The catalog's name lookups and the decision parser: what a model's reply becomes."""

import itertools
import json
import random
import time
from collections.abc import Iterator
from typing import Any

import pytest

from moba_env import Engine
from moba_env.catalog import Catalog
from moba_env.llm.actions import (
    _ACTIONS,
    _ORDERS,
    EXAMPLE_DECISIONS,
    MAX_REPLY_CHARS,
    Decision,
    action_format,
    example_decisions,
    extract_last_json_object,
    parse_decision,
)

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


@pytest.fixture(scope="module")
def catalog() -> Catalog:
    return Catalog(Engine(1).catalog())


def test_catalog_landmarks_resolve_however_written(catalog: Catalog) -> None:
    landmarks = {lm["name"]: tuple(lm["pos"]) for lm in catalog.raw["landmarks"]}
    for name in ["blue haste camp", "Blue  Haste-Camp", " BLUE_haste camp\t", "blue -_ haste camp"]:
        assert catalog.landmark(name) == landmarks["blue haste camp"], name
    for name, pos in landmarks.items():
        assert catalog.landmark(name.upper()) == pos
    for name in ["bluehaste camp", "blue haste", "haste camp", "", "-"]:
        assert catalog.landmark(name) is None, name


def test_catalog_aliases_resolve(catalog: Catalog) -> None:
    assert catalog.raw["landmark_aliases"] == {"mid lane": "map center"}
    assert catalog.landmark("Mid_Lane") == catalog.landmark("map center") is not None


def test_catalog_items_by_id_or_display_name(catalog: Catalog) -> None:
    for item in catalog.raw["items"]:
        assert catalog.item(item["id"]) == catalog.item(item["name"]) == item["id"]
    assert catalog.item("HEALTH-potion") == catalog.item(" health potion ") == "health_potion"
    assert catalog.item("sword") is None
    assert catalog.item("health") is None


def test_catalog_camps_by_name(catalog: Catalog) -> None:
    for camp in catalog.raw["camps"]:
        assert catalog.camp(camp["name"].title()) == camp["name"]
    assert catalog.camp("Red_Golem-Camp") == "red golem camp"
    # Landmarks that are not camps.
    assert catalog.camp("red fountain") is None
    assert catalog.camp("mid lane") is None
    assert catalog.camp("golem camp") is None


def test_catalog_seats_and_roles(catalog: Catalog) -> None:
    assert catalog.seat(7) == {"seat": 7, "team": "red", "role": "mid", "champion": "vesper"}
    for seat in catalog.raw["seats"]:
        assert catalog.seat(seat["seat"]) == seat
        assert catalog.seat_of(seat["team"], seat["role"]) == seat["seat"]
    assert catalog.seat_of("red", " Support") == 9
    for bad in [10, -1]:
        with pytest.raises(KeyError):
            catalog.seat(bad)
    with pytest.raises(KeyError):
        catalog.seat_of("blue", "tank")
    with pytest.raises(KeyError):
        catalog.seat_of("green", "top")


def test_catalog_champions_by_name(catalog: Catalog) -> None:
    for champion in catalog.raw["champions"]:
        assert catalog.champion(champion["name"].upper()) is champion
    with pytest.raises(KeyError):
        catalog.champion("ahri")


def test_extract_last_object_wins_over_earlier_examples() -> None:
    text = (
        'The format looks like {"standing_order": {"type": "hold"}}, so I could hold.\n'
        'Or farm: {"standing_order": {"type": "farm", "lane": "top"}}. Final answer:\n'
        '{"standing_order": {"type": "push", "lane": "mid"}, "chat": "pushing mid"}\n'
        "Good luck!"
    )
    assert extract_last_json_object(text) == {
        "standing_order": {"type": "push", "lane": "mid"},
        "chat": "pushing mid",
    }


def test_extract_object_inside_code_fence() -> None:
    text = 'Here it is:\n```json\n{\n  "actions": [{"type": "recall"}]\n}\n```\n'
    assert extract_last_json_object(text) == {"actions": [{"type": "recall"}]}


def test_extract_braces_inside_strings_do_not_confuse() -> None:
    text = '{"chat": "a } and a { and \\"{}\\"", "notes": "}}}"} trailing {not json}'
    assert extract_last_json_object(text) == {"chat": 'a } and a { and "{}"', "notes": "}}}"}


def test_extract_nested_object_is_not_the_top_level() -> None:
    text = 'x {"standing_order": {"type": "hold"}} y'
    assert extract_last_json_object(text) == {"standing_order": {"type": "hold"}}


def test_extract_array_holding_objects_yields_its_last_object() -> None:
    text = '[{"chat": "first"}, {"standing_order": {"type": "retreat"}}]'
    assert extract_last_json_object(text) == {"standing_order": {"type": "retreat"}}
    assert extract_last_json_object('["hold", "retreat"]') is None


@pytest.mark.parametrize(
    "text",
    [
        "",
        "I will hold.",
        "{",
        "}{",
        "{not: json}",
        "{'single': 'quotes'}",
        '{"standing_order": {"type": "move_to", "point": [1200, 3',
        '[{"chat": "cut off',
    ],
)
def test_extract_finds_nothing(text: str) -> None:
    assert extract_last_json_object(text) is None


def test_extract_cut_off_outer_object_yields_a_complete_inner_one() -> None:
    """The scan moves one character on past an object it cannot read, so it finds the
    complete objects inside a cut-off one."""
    text = '{"standing_order": {"type": "hold"}, "actions": [{"type": "rec'
    assert extract_last_json_object(text) == {"type": "hold"}


@pytest.mark.parametrize(
    "text",
    [
        "{" * 200_000,
        "{x} " * 50_000,
        '{"a": ' * 2_000,
        '{"a": ' + "[" * 1_000_000,
        '{"a": ' + "9" * 10_000 + "}",
    ],
    ids=["open_braces", "prose_braces", "cut_off_nesting", "too_deep", "huge_int"],
)
def test_extract_survives_pathological_text(text: str) -> None:
    """Nothing is found, quickly, and nothing raises."""
    started = time.perf_counter()
    assert extract_last_json_object(text) is None
    # The bound catches quadratic blowups, which take tens of seconds here; it does not
    # measure speed, so a slow machine stays well inside it.
    assert time.perf_counter() - started < 5.0


def plain_scan(text: str) -> dict[str, Any] | None:
    """The brief's scan, trying every `{`: what `extract_last_json_object` must match."""
    decoder = json.JSONDecoder()
    found, i = None, 0
    while (i := text.find("{", i)) != -1:
        try:
            found, i = decoder.raw_decode(text, i)
        except ValueError:
            i += 1
    return found


def test_extract_matches_the_plain_scan() -> None:
    """Skipping each `{` that cannot open an object changes nothing."""
    parts = ["{", "}", '"', ":", ",", " ", "\n", "\t", "[", "]", "1", "a", '"k"', "\\", "é"]
    parts += ['{"a": 1}', "{ }", '{\n"x": [1, {"y": 2}]}', '{"', '"}', "NaN", "true"]
    rng = random.Random(7)
    found = 0
    for _ in range(20_000):
        text = "".join(rng.choice(parts) for _ in range(rng.randint(0, 30)))
        expected = plain_scan(text)
        # Compared as JSON, since a decoded NaN is not equal to itself.
        assert json.dumps(extract_last_json_object(text)) == json.dumps(expected), text
        found += expected is not None
    assert found > 10_000


def parse(catalog: Catalog, decision: dict[str, Any] | str, seat: int = 0) -> Decision:
    """Parses `decision` (JSON text, or an object to write as JSON) for `seat`, Blue top
    by default."""
    text = decision if isinstance(decision, str) else json.dumps(decision)
    return parse_decision(text, seat, catalog)


def order(catalog: Catalog, command: Any, seat: int = 0) -> Decision:
    return parse(catalog, {"standing_order": command}, seat)


def action(catalog: Catalog, command: Any, seat: int = 0) -> Decision:
    return parse(catalog, {"actions": [command]}, seat)


def issues_cleanly(engine: Engine, seat: int, decision: Decision) -> None:
    """Issues everything `decision` carries: each is accepted or refused, never raises."""
    commands = [decision.standing_order, *decision.actions]
    for command in (c for c in commands if c is not None):
        result = engine.issue(seat, command)
        assert result is None or isinstance(result, str), (command, result)


# Each team's top laner, whom its examples are written for.
TOPS = {"blue": 0, "red": 5}


@pytest.mark.parametrize("team", TOPS)
def test_format_example_wards_are_placeable_as_written(catalog: Catalog, team: str) -> None:
    """A ward point beyond placement range is refused, so every example's ward is within it
    of the team's top laner at the start, whom the team's examples are written for."""
    seat = TOPS[team]
    examples = example_decisions(team, catalog)
    placed = 0
    for example in examples:
        engine = Engine(1)
        decision = parse(catalog, json.dumps(example), seat)
        if decision.standing_order is not None:
            engine.issue(seat, decision.standing_order)
        for action in decision.actions:
            result = engine.issue(seat, action)
            if action["type"] == "place_ward":
                assert result is None, (example, result)
                placed += 1
    wards = sum(
        action["type"] == "place_ward"
        for example in examples
        for action in example.get("actions", [])
    )
    assert placed == wards >= 1


def mirrored(value: Any, key: str | None = None) -> Any:
    """`value` on the other side of the map: each point reflected across the
    anti-diagonal and each team word in a name swapped."""
    size = 12000
    if isinstance(value, dict):
        return {k: mirrored(v, k) for k, v in value.items()}
    if key == "point" and isinstance(value, list):
        return [size - value[1], size - value[0]]
    if key in ("point", "camp") and isinstance(value, str):
        return " ".join({"blue": "red", "red": "blue"}.get(w, w) for w in value.split(" "))
    if isinstance(value, list):
        return [mirrored(v) for v in value]
    return value


def test_red_examples_are_blue_mirrored_and_play_alike(catalog: Catalog) -> None:
    """Red's examples are Blue's on Red's side of the map, so a mirror match favours
    neither side: each, issued for Red top at the start, gets what Blue's gets for Blue
    top."""
    assert example_decisions("blue", catalog) == EXAMPLE_DECISIONS
    red = example_decisions("red", catalog)
    assert red == [mirrored(example) for example in EXAMPLE_DECISIONS]
    assert red != EXAMPLE_DECISIONS
    assert {"standing_order": {"type": "clear_camp", "camp": "red haste camp"}} in red
    results = {}
    for team, examples in (("blue", EXAMPLE_DECISIONS), ("red", red)):
        results[team] = []
        for example in examples:
            engine = Engine(1)
            decision = parse(catalog, json.dumps(example), TOPS[team])
            assert decision.errors == [], example
            commands = [decision.standing_order, *decision.actions]
            results[team].append([engine.issue(TOPS[team], c) for c in commands if c is not None])
    assert results["red"] == results["blue"]


def test_last_object_wins_over_earlier_examples(catalog: Catalog) -> None:
    text = (
        'The format says {"standing_order": {"type": "hold"}} would hold, and\n'
        '{"standing_order": {"type": "farm", "lane": "top"}} would farm. I will push:\n'
        '{"standing_order": {"type": "push", "lane": "mid"}, "actions": [{"type": "recall"}]}'
    )
    decision = parse(catalog, text)
    assert decision.valid and decision.failure is None
    assert decision.standing_order == {"type": "push", "lane": "mid"}
    assert decision.actions == [{"type": "recall"}]
    assert decision.errors == []


def test_object_inside_code_fence(catalog: Catalog) -> None:
    text = 'Plan: back off.\n```json\n{\n  "standing_order": {"type": "retreat"}\n}\n```'
    decision = parse(catalog, text)
    assert decision.valid
    assert decision.standing_order == {"type": "retreat"}


def test_braces_inside_strings_do_not_confuse(catalog: Catalog) -> None:
    text = '{"chat": "}} {not json} {", "notes": "{\\"x\\": 1}", "actions": [{"type": "heal"}]}'
    decision = parse(catalog, text)
    assert decision.valid
    assert decision.chat == "}} {not json} {"
    assert decision.notes == '{"x": 1}'
    assert decision.actions == [{"type": "heal"}]


def assert_invalid(decision: Decision, failure: str) -> None:
    assert decision == Decision(
        valid=False,
        failure=failure,
        standing_order=None,
        actions=[],
        chat=None,
        chat_truncated=False,
        notes=None,
        notes_truncated=False,
        errors=[],
    )


CUT = "reply cut off inside a JSON object"


def test_truncated_json_is_invalid_decision(catalog: Catalog) -> None:
    for text in [
        'Moving up.\n{"standing_order": {"type": "move_to", "point": [1200, 3',
        # The scan picks the complete inner object, but the reply was cut around it.
        '{"standing_order": {"type": "hold"}, "actions": [{"type": "rec',
        '{"standing_order": {"type": "push", "lane": "mid"}, "chat": "pushing m',
        (
            'Example: {"standing_order": {"type": "hold"}}. Mine:\n'
            '{"standing_order": {"type": "retreat"}, "notes": "low'
        ),
        "```json\n{",
        # A second answer, cut: the last complete object is inside it, not the first.
        (
            '{"standing_order": {"type": "farm", "lane": "bot"}}\n'
            '{"standing_order": {"type": "hold"}, "cha'
        ),
    ]:
        assert_invalid(parse(catalog, text), CUT)


# A reply with every kind of value: each proper prefix of its object is a cut reply.
RICH_REPLY = (
    '{"standing_order": {"type": "move_to", "point": [-1.5e+3, 20]}, "chat": "a\\"b\\u00e9 c",'
    ' "x": [true, false, null, NaN, -Infinity, 0.25E-2, {}], "notes": "\\ud83d\\ude00"}'
)


@pytest.mark.parametrize(
    "reply", [RICH_REPLY, *map(json.dumps, EXAMPLE_DECISIONS)], ids=lambda r: r[:30]
)
def test_every_cut_of_a_reply_is_invalid(catalog: Catalog, reply: str) -> None:
    """Wherever a reply is cut inside its object (in a key, a string, an escape, a
    number, a literal, or between them), the decision says it was cut off."""
    assert parse(catalog, reply).valid
    for end in range(1, len(reply)):
        decision = parse(catalog, "Thinking it over.\n" + reply[:end])
        assert decision.failure == CUT, reply[:end]


def test_complete_answer_stands_before_a_stray_brace(catalog: Catalog) -> None:
    answer = '{"standing_order": {"type": "farm", "lane": "bot"}}'
    for after in [
        "\nIn JSON, use { for objects and } to close them.",
        ' I also thought of {"x"} and {"y": }.',
        "\nThat is all {",
        # An unclosed object after the complete answer does not replace it.
        '\n{"chat": "and one more thi',
    ]:
        decision = parse(catalog, answer + after)
        assert decision.valid, after
        assert decision.standing_order == {"type": "farm", "lane": "bot"}, after


@pytest.mark.parametrize("text", ["", "   ", "I will farm top.", "{standing_order: hold}"])
def test_no_json_is_invalid_decision(catalog: Catalog, text: str) -> None:
    assert_invalid(parse(catalog, text), "no JSON object found")


def test_decision_after_pathological_text_is_read_quickly(catalog: Catalog) -> None:
    """Objects nested without end cost the scan time quadratic in their length (this
    prefix alone takes about half a minute); only the reply's last `MAX_REPLY_CHARS`
    characters are read, so the decision after them is found at once."""
    text = '{"a": ' * 40_000 + "x\n" + '{"standing_order": {"type": "hold"}}'
    started = time.perf_counter()
    decision = parse(catalog, text)
    assert decision.valid and decision.standing_order == {"type": "hold"}
    # The bound catches quadratic blowups (tens of seconds here), not speed.
    assert time.perf_counter() - started < 5.0


def test_only_the_last_max_reply_chars_are_read(catalog: Catalog) -> None:
    answer = '{"standing_order": {"type": "hold"}}'
    assert parse(catalog, answer + " " * (MAX_REPLY_CHARS - len(answer))).valid
    assert_invalid(parse(catalog, answer + " " * MAX_REPLY_CHARS), "no JSON object found")


def test_none_text_is_invalid_decision(catalog: Catalog) -> None:
    assert_invalid(parse_decision(None, 0, catalog), "no response")


def test_top_level_array_is_invalid_decision(catalog: Catalog) -> None:
    assert_invalid(parse(catalog, '["hold"]'), "no JSON object found")
    assert_invalid(parse(catalog, '[{"type": "hold"'), CUT)
    # An array holding an object yields the object: the model meant it.
    wrapped = parse(catalog, '[{"standing_order": {"type": "hold"}}]')
    assert wrapped.valid and wrapped.standing_order == {"type": "hold"}


def test_empty_object_or_null_keys_is_an_empty_valid_decision(catalog: Catalog) -> None:
    for text in ["{}", '{"thoughts": "none", "standing_order": null, "chat": null}']:
        decision = parse(catalog, text)
        assert decision == Decision(
            valid=True,
            failure=None,
            standing_order=None,
            actions=[],
            chat=None,
            chat_truncated=False,
            notes=None,
            notes_truncated=False,
            errors=[],
        )


def not_a_decision(*keys: str) -> str:
    return (
        f"the last JSON object is not a decision (it has {', '.join(keys)};"
        ' a decision has "standing_order", "actions", "chat", "notes");'
        " check for trailing commas or comments"
    )


@pytest.mark.parametrize(
    ("text", "failure"),
    [
        # A trailing comma breaks the outer object, so the scan finds the inner ones.
        (
            '{"standing_order": {"type": "hold"}, "actions": [{"type": "buy", "item": "boots"}],}',
            not_a_decision('"type"', '"item"'),
        ),
        (
            '{\n  // farm top\n  "standing_order": {"type": "farm", "lane": "top"}\n}',
            not_a_decision('"type"', '"lane"'),
        ),
        ('{\'standing_order\': {"type": "hold"}}', not_a_decision('"type"')),
        ('{"standingOrder": {"type": "hold"}}', not_a_decision('"standingOrder"')),
        (
            '{"decision": {"standing_order": {"type": "hold"}}}',
            not_a_decision('"decision"'),
        ),
        (
            'Summary of my plan: {"confidence": 0.8, "plan": "farm"}',
            not_a_decision('"confidence"', '"plan"'),
        ),
        (
            '{"' + "k" * 30 + '": 1, "b": 2, "c": 3, "d": 4}',
            not_a_decision('"' + "k" * 18 + '"...', '"b"', '"c"', "..."),
        ),
    ],
    ids=["trailing_comma", "comment", "single_quotes", "camel_case", "wrapped", "summary", "many"],
)
def test_last_object_that_is_not_a_decision_is_invalid(
    catalog: Catalog, text: str, failure: str
) -> None:
    assert_invalid(parse(catalog, text), failure)


def test_decision_keys_read_in_any_case_and_spacing(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {
            "Standing Order": {"type": "hold"},
            "Actions": [{"type": "recall"}],
            " CHAT": "omw",
            "notes ": "n",
            "plan": "ignored beside decision keys",
        },
    )
    assert decision.valid and decision.errors == []
    assert decision.standing_order == {"type": "hold"}
    assert decision.actions == [{"type": "recall"}]
    assert (decision.chat, decision.notes) == ("omw", "n")
    for key in ["standing-order", "STANDING_ORDER", "standing  order"]:
        assert parse(catalog, {key: {"type": "retreat"}}).standing_order == {"type": "retreat"}


def test_first_non_null_of_keys_alike_wins(catalog: Catalog) -> None:
    """Keys that read as the same decision key: the first one not null is taken."""
    recall = [{"type": "recall"}]
    for text in [
        '{"actions": [{"type": "recall"}], "Actions": null}',
        '{"Actions": null, "actions": [{"type": "recall"}]}',
        '{"actions": null, "ACTIONS": [{"type": "recall"}], "Actions": [{"type": "heal"}]}',
    ]:
        assert parse(catalog, text).actions == recall, text
    decision = parse(catalog, '{"chat": "a", "Chat": "b", "notes": null, "NOTES": "n"}')
    assert (decision.chat, decision.notes) == ("a", "n")


def test_landmark_names_resolve_case_insensitively(catalog: Catalog) -> None:
    camp = catalog.landmark("blue haste camp")
    assert camp is not None
    decision = order(catalog, {"type": "move_to", "point": "Blue  Haste-Camp"})
    assert decision.standing_order == {"type": "move_to", "point": list(camp)}
    decision = order(catalog, {"type": "clear_camp", "camp": " BLUE_haste camp"})
    assert decision.standing_order == {"type": "clear_camp", "camp": "blue haste camp"}
    assert decision.errors == []


def test_unknown_landmark_is_element_error(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {
            "standing_order": {"type": "move_to", "point": "blue shop"},
            "actions": [
                {"type": "flash", "point": "behind the tower"},
                {"type": "recall"},
                {"type": "ping", "point": 3, "kind": "danger"},
            ],
        },
    )
    assert decision.valid
    assert decision.standing_order is None
    assert decision.actions == [{"type": "recall"}]
    assert decision.errors == [
        'standing_order: unknown landmark "blue shop"',
        'actions[0]: unknown landmark "behind the tower"',
        "actions[2]: point must be [x, y] or a landmark name, got 3",
    ]


def test_alias_resolves(catalog: Catalog) -> None:
    center = catalog.landmark("map center")
    assert center is not None
    decision = order(catalog, {"type": "attack_move", "point": "mid lane"})
    assert decision.standing_order == {"type": "attack_move", "point": list(center)}


def test_points_are_two_finite_numbers(catalog: Catalog) -> None:
    decision = action(catalog, {"type": "flash", "point": [1200, 3400.5]})
    assert decision.actions == [{"type": "flash", "point": [1200.0, 3400.5]}]
    assert all(type(x) is float for x in decision.actions[0]["point"])
    # 3e38 is the edge of a 32-bit float; 1e39 and 10**400 are beyond it.
    assert action(catalog, {"type": "flash", "point": [3e38, -3e38]}).errors == []
    for point in ["[1e39, 0]", "[0, -1e39]", "[NaN, 0]", "[0, Infinity]", f"[{10**400}, 0]"]:
        text = '{"actions": [{"type": "flash", "point": ' + point + "}]}"
        decision = parse(catalog, text)
        assert decision.actions == [], point
        assert decision.errors == [
            "actions[0]: point must be [x, y] or a landmark name, got an array"
        ]
    for point in [[1], [1, 2, 3], [True, 2], [1, "2"], {"x": 1, "y": 2}, [[1, 2]]]:
        assert action(catalog, {"type": "flash", "point": point}).actions == [], point


def test_unit_as_hash_string(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {
            "standing_order": {"type": "attack_unit", "target": "#12", "cast": ["q", "E"]},
            "actions": [
                {"type": "cast", "ability": "w", "unit": "#7"},
                {"type": "smite", "target": 12},
                {"type": "smite", "target": "#0"},
                {"type": "smite", "target": "#4294967295"},
            ],
        },
    )
    assert decision.errors == []
    assert decision.standing_order == {"type": "attack_unit", "target": 12, "cast": ["Q", "E"]}
    assert decision.actions == [
        {"type": "cast", "ability": "W", "unit": 7},
        {"type": "smite", "target": 12},
        {"type": "smite", "target": 0},
        {"type": "smite", "target": 4294967295},
    ]


@pytest.mark.parametrize(
    ("target", "shown"),
    [
        ("#abc", '"#abc"'),
        ("12", '"12"'),
        ("#", '"#"'),
        ("# 12", '"# 12"'),
        ("#-1", '"#-1"'),
        ("#4294967296", '"#4294967296"'),
        (-1, "-1"),
        (2**32, "4294967296"),
        (1.0, "1.0"),
        (True, "true"),
        ([12], "an array"),
    ],
)
def test_bad_unit_is_element_error(catalog: Catalog, target: Any, shown: str) -> None:
    decision = action(catalog, {"type": "smite", "target": target})
    assert decision.actions == []
    assert decision.errors == [
        f'actions[0]: target must be a unit id such as 12 or "#12", got {shown}'
    ]


def test_item_by_display_name(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {
            "actions": [
                {"type": "buy", "item": "Health Potion"},
                {"type": "sell", "item": "iron-blade"},
                {"type": "buy", "item": "sword"},
                {"type": "buy", "item": "sentry_ward"},
            ]
        },
    )
    assert decision.actions == [
        {"type": "buy", "item": "health_potion"},
        {"type": "sell", "item": "iron_blade"},
        {"type": "buy", "item": "sentry_ward"},
    ]
    assert decision.errors == ['actions[2]: unknown item "sword"']


def test_ability_letters_in_any_case(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {"actions": [{"type": "level_up", "ability": "r"}, {"type": "cast", "ability": "e"}]},
    )
    assert decision.actions == [
        {"type": "level_up", "ability": "R"},
        {"type": "cast", "ability": "E"},
    ]
    for bad in ["x", "QW", "", 1]:
        decision = action(catalog, {"type": "level_up", "ability": bad})
        shown = json.dumps(bad)
        assert decision.errors == [
            f'actions[0]: ability must be "Q", "W", "E", or "R", got {shown}'
        ]
    decision = order(catalog, {"type": "attack_unit", "target": 3, "cast": ["Q", "x"]})
    assert decision.errors == ['standing_order: cast[1] must be "Q", "W", "E", or "R", got "x"']
    decision = order(catalog, {"type": "attack_unit", "target": 3, "cast": "Q"})
    assert decision.errors == ['standing_order: cast must be an array of abilities, got "Q"']


def test_command_types_and_values_in_any_case_and_spacing(catalog: Catalog) -> None:
    """Command types, lanes, objectives, and ward and ping kinds read like names do."""
    decision = parse(
        catalog,
        {
            "standing_order": {"type": "Move To", "point": [1, 2]},
            "actions": [
                {"type": "PING", "point": [1, 2], "kind": "on my way"},
                {"type": "place-ward", "point": [1, 2], "kind": " Sentry "},
                {"type": "use__Potion"},
                {"type": "level  up", "ability": "q"},
            ],
        },
    )
    assert decision.errors == []
    assert decision.standing_order == {"type": "move_to", "point": [1.0, 2.0]}
    assert decision.actions == [
        {"type": "ping", "point": [1.0, 2.0], "kind": "on_my_way"},
        {"type": "place_ward", "point": [1.0, 2.0], "kind": "sentry"},
        {"type": "use_potion"},
        {"type": "level_up", "ability": "Q"},
    ]
    issues_cleanly(Engine(1), 0, decision)
    for command, expected in [
        ({"type": "FARM", "lane": "MID"}, {"type": "farm", "lane": "mid"}),
        ({"type": "push", "lane": " Bot\t"}, {"type": "push", "lane": "bot"}),
        (
            {"type": "Take-Objective", "objective": "Titan"},
            {"type": "take_objective", "objective": "titan"},
        ),
        ({"type": " hold "}, {"type": "hold"}),
    ]:
        assert order(catalog, command).standing_order == expected, command
    # A misplaced or unknown type is named as given; the wire name says where it goes.
    assert order(catalog, {"type": "Use Potion"}).errors == [
        "standing_order: use_potion is an action, not a standing order"
    ]
    assert action(catalog, {"type": "MOVE TO", "point": [1, 2]}).errors == [
        "actions[0]: move_to is a standing order, not an action"
    ]
    # Separators split words; their absence does not.
    assert order(catalog, {"type": "MoveTo", "point": [1, 2]}).errors == [
        'standing_order: unknown command type "MoveTo"'
    ]
    assert action(catalog, {"type": "ping", "point": [1, 2], "kind": "onmyway"}).errors == [
        'actions[0]: kind must be "danger", "on_my_way", "assist", or "objective", got "onmyway"'
    ]


def test_place_ward_kind_defaults_to_stealth(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {
            "actions": [
                {"type": "place_ward", "point": [1000, 2000]},
                {"type": "place_ward", "point": [1000, 2000], "kind": "sentry"},
                {"type": "place_ward", "point": [1000, 2000], "kind": None},
                {"type": "place_ward", "point": [1000, 2000], "kind": "pink"},
            ]
        },
    )
    point = [1000.0, 2000.0]
    assert decision.actions == [
        {"type": "place_ward", "point": point, "kind": "stealth"},
        {"type": "place_ward", "point": point, "kind": "sentry"},
        {"type": "place_ward", "point": point, "kind": "stealth"},
    ]
    assert decision.errors == ['actions[3]: kind must be "stealth" or "sentry", got "pink"']


def test_follow_by_role_name_must_be_ally(catalog: Catalog) -> None:
    def follow(ally: Any, seat: int = 0) -> Decision:
        return order(catalog, {"type": "follow", "ally": ally}, seat)

    assert follow("Jungle").standing_order == {"type": "follow", "ally": 1}
    assert follow("support", seat=7).standing_order == {"type": "follow", "ally": 9}
    assert follow(3).standing_order == {"type": "follow", "ally": 3}
    assert follow(5, seat=9).standing_order == {"type": "follow", "ally": 5}
    for ally, seat, error in [
        ("top", 0, "cannot follow yourself"),
        (0, 0, "cannot follow yourself"),
        ("Mid", 7, "cannot follow yourself"),
        (6, 0, "ally must be an ally's seat or role, got 6"),
        (2, 7, "ally must be an ally's seat or role, got 2"),
        (10, 0, "ally must be an ally's seat or role, got 10"),
        (True, 0, "ally must be an ally's seat or role, got true"),
        ("red jungle", 0, 'unknown role "red jungle"'),
        ("adc", 0, 'unknown role "adc"'),
    ]:
        decision = follow(ally, seat)
        assert decision.standing_order is None
        assert decision.errors == [f"standing_order: {error}"], (ally, seat)


def test_chat_cut_to_200_and_flagged(catalog: Catalog) -> None:
    decision = parse(catalog, {"chat": "é" * 250})
    assert decision.chat == "é" * 200
    assert decision.chat_truncated
    assert decision.errors == []
    decision = parse(catalog, {"chat": "x" * 200})
    assert decision.chat == "x" * 200
    assert not decision.chat_truncated


def test_notes_cut_to_2000(catalog: Catalog) -> None:
    decision = parse(catalog, {"notes": "n" * 2500})
    assert (decision.notes, decision.notes_truncated) == ("n" * 2000, True)
    kept = parse(catalog, {"notes": "n" * 2000})
    assert (kept.notes, kept.notes_truncated) == ("n" * 2000, False)
    assert decision.errors == []


@pytest.mark.parametrize("value", [3, True, ["hi"], {"text": "hi"}])
def test_chat_and_notes_must_be_strings(catalog: Catalog, value: Any) -> None:
    decision = parse(catalog, {"chat": value, "notes": value, "actions": [{"type": "heal"}]})
    assert decision.valid
    assert (decision.chat, decision.notes, decision.chat_truncated) == (None, None, False)
    assert decision.actions == [{"type": "heal"}]
    shown = {list: "an array", dict: "an object"}.get(type(value)) or json.dumps(value)
    assert decision.errors == [
        f"chat: must be a string, got {shown}",
        f"notes: must be a string, got {shown}",
    ]


def test_actions_past_the_eighth_dropped_with_one_error(catalog: Catalog) -> None:
    actions = [{"type": "ping", "point": [i, i], "kind": "assist"} for i in range(10)]
    decision = parse(catalog, {"actions": actions})
    assert decision.actions == [
        {**a, "point": [float(i), float(i)]} for i, a in enumerate(actions[:8])
    ]
    assert decision.errors == ["actions[8..9]: dropped 2 actions, at most 8 are taken"]
    decision = parse(catalog, {"actions": [{"type": "heal"}] * 1000})
    assert decision.actions == [{"type": "heal"}] * 8
    assert decision.errors == ["actions[8..999]: dropped 992 actions, at most 8 are taken"]
    decision = parse(catalog, {"actions": [{"type": "heal"}] * 9})
    assert decision.errors == ["actions[8]: dropped 1 action, at most 8 are taken"]


def test_every_shown_value_is_cut(catalog: Catalog) -> None:
    """A huge number in a bad element costs the next prompt a few dozen characters, as a
    long string does (eight of them, still within `MAX_REPLY_CHARS`)."""
    huge = int("7" * 3000)
    decision = parse(catalog, {"actions": [{"type": "smite", "target": huge}] * 8})
    assert decision.errors == [
        f'actions[{i}]: target must be a unit id such as 12 or "#12", got {"7" * 40}...'
        for i in range(8)
    ]
    decision = parse(catalog, {"standing_order": {"type": "follow", "ally": 10**60}})
    assert decision.errors == [
        f"standing_order: ally must be an ally's seat or role, got {'1' + '0' * 39}..."
    ]
    # A string is cut once escaped, quotes included, and only between characters, so no
    # escape is split and an astral character stays whole.
    for value, kept in [
        ("\x00" * 40, "\\u0000" * 6),
        ('"' * 39, '\\"' * 19),
        ("\U0001f600" * 50, "\U0001f600" * 38),
    ]:
        decision = parse(catalog, {"actions": [{"type": "buy", "item": value}]})
        assert decision.errors == [f'actions[0]: unknown item "{kept}"...']
        decision.errors[0].encode("utf-8")


def test_unpaired_surrogates_are_replaced(catalog: Catalog) -> None:
    """A lone surrogate in a reply's strings cannot reach a prompt or a UTF-8 log."""
    decision = parse(
        catalog,
        '{"chat": "hi \\ud800", "notes": "\\udfff x",'
        ' "actions": [{"type": "buy", "item": "\\ud800sword"}]}',
    )
    assert (decision.chat, decision.notes) == ("hi ?", "? x")
    assert decision.errors == ['actions[0]: unknown item "?sword"']
    failure = parse(catalog, '{"\\ud800": 1}').failure
    assert failure == not_a_decision('"?"')
    for text in [decision.chat, decision.notes, *decision.errors, failure]:
        text.encode("utf-8")
    # A pair is one character, kept.
    assert parse(catalog, '{"chat": "\\ud83d\\ude00"}').chat == "\U0001f600"


def test_action_in_standing_order_is_element_error(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {
            "standing_order": {"type": "recall"},
            "actions": [{"type": "retreat"}, {"type": "heal"}, {"type": "follow", "ally": 1}],
        },
    )
    assert decision.standing_order is None
    assert decision.actions == [{"type": "heal"}]
    assert decision.errors == [
        "standing_order: recall is an action, not a standing order",
        "actions[0]: retreat is a standing order, not an action",
        "actions[2]: follow is a standing order, not an action",
    ]


def test_unknown_key_is_named(catalog: Catalog) -> None:
    decision = parse(
        catalog,
        {
            "standing_order": {"type": "move_to", "pos": [1, 2]},
            "actions": [
                {"type": "recall", "now": True},
                {"type": "cast", "ability": "Q", "target": 3},
                {"type": "ping", "point": [1, 2], "knd": "danger", "kind": "danger"},
            ],
        },
    )
    assert decision.standing_order is None and decision.actions == []
    assert decision.errors == [
        'standing_order: unknown key "pos" (move_to takes "point")',
        'actions[0]: unknown key "now" (recall takes only "type")',
        'actions[1]: unknown key "target" (cast takes "ability", "unit", "point")',
        'actions[2]: unknown key "knd" (ping takes "point", "kind")',
    ]


@pytest.mark.parametrize(
    ("command", "error"),
    [
        ("hold", 'must be an object, got "hold"'),
        (["hold"], "must be an object, got an array"),
        ({}, 'missing key "type"'),
        ({"type": None}, 'missing key "type"'),
        ({"type": 3}, "type must be a string, got 3"),
        ({"type": "MoveTo"}, 'unknown command type "MoveTo"'),
        ({"type": "fly", "speed": 3}, 'unknown command type "fly"'),
        ({"type": "x" * 100}, 'unknown command type "' + "x" * 38 + '"...'),
        ({"type": "move_to"}, 'move_to needs "point"'),
        ({"type": "move_to", "point": None}, 'move_to needs "point"'),
        ({"type": "farm", "lane": "jungle"}, 'lane must be "top", "mid", or "bot", got "jungle"'),
        (
            {"type": "push", "lane": "middle"},
            'lane must be "top", "mid", or "bot", got "middle"',
        ),
        ({"type": "clear_camp", "camp": "red fountain"}, 'unknown camp "red fountain"'),
        ({"type": "clear_camp", "camp": 3}, "unknown camp 3"),
        (
            {"type": "take_objective", "objective": "baron"},
            'objective must be "ember" or "titan", got "baron"',
        ),
        ({"type": "attack_unit", "cast": ["Q"]}, 'attack_unit needs "target"'),
    ],
)
def test_bad_order_is_element_error(catalog: Catalog, command: Any, error: str) -> None:
    decision = parse(catalog, {"standing_order": command, "actions": [{"type": "recall"}]})
    assert decision.valid
    assert decision.standing_order is None
    assert decision.actions == [{"type": "recall"}]
    assert decision.errors == [f"standing_order: {error}"]


@pytest.mark.parametrize(
    ("command", "error"),
    [
        (None, "must be an object, got null"),
        (
            {"type": "cast", "ability": "Q", "unit": 3, "point": [1, 2]},
            'cast takes "unit" or "point", not both',
        ),
        ({"type": "cast"}, 'cast needs "ability"'),
        ({"type": "ping", "point": [1, 2]}, 'ping needs "kind"'),
        (
            {"type": "ping", "point": [1, 2], "kind": "help"},
            'kind must be "danger", "on_my_way", "assist", or "objective", got "help"',
        ),
        ({"type": "buy"}, 'buy needs "item"'),
        ({"type": "sell", "item": ["boots"]}, "unknown item an array"),
    ],
)
def test_bad_action_is_element_error(catalog: Catalog, command: Any, error: str) -> None:
    decision = parse(catalog, {"actions": [{"type": "heal"}, command]})
    assert decision.actions == [{"type": "heal"}]
    assert decision.errors == [f"actions[1]: {error}"]


def test_cast_with_one_target_and_a_null_other(catalog: Catalog) -> None:
    decision = action(catalog, {"type": "cast", "ability": "q", "unit": None, "point": [5, 6]})
    assert decision.actions == [{"type": "cast", "ability": "Q", "point": [5.0, 6.0]}]


@pytest.mark.parametrize("actions", ['{"type": "recall"}', '"recall"', "3", "true"])
def test_actions_must_be_an_array(catalog: Catalog, actions: str) -> None:
    text = '{"standing_order": {"type": "hold"}, "actions": ' + actions + "}"
    decision = parse(catalog, text)
    assert decision.standing_order == {"type": "hold"}
    assert decision.actions == []
    assert len(decision.errors) == 1
    assert decision.errors[0].startswith("actions: must be an array, got ")


@pytest.mark.parametrize("team", TOPS)
def test_every_format_example_is_accepted_by_engine(catalog: Catalog, team: str) -> None:
    lines = action_format(team, catalog).splitlines()
    shown: list[dict[str, Any]] = []
    for example in example_decisions(team, catalog):
        assert json.dumps(example) in lines
        given = [example.get("standing_order"), *example.get("actions", [])]
        shown += [c for c in given if c is not None]
        # The examples are written for the team's top laner: every element reads.
        decision = parse(catalog, json.dumps(example), TOPS[team])
        assert decision.errors == [], example
        assert len(decision.actions) == len(example.get("actions", []))
        assert (decision.standing_order is None) == ("standing_order" not in example)
        assert decision.chat == example.get("chat") and not decision.chat_truncated
        assert decision.notes == example.get("notes")
        issues_cleanly(Engine(1), TOPS[team], decision)
        # Every other seat issues whatever it reads (following its own role is an error).
        for seat in set(range(10)) - {TOPS[team]}:
            issues_cleanly(Engine(1), seat, parse(catalog, json.dumps(example), seat))
    assert {c["type"] for c in shown} == COMMAND_TYPES
    item_ids = {item["id"] for item in catalog.raw["items"]}
    conveniences = {
        "landmark point": [c for c in shown if isinstance(c.get("point"), str)],
        '"#N" unit': [c for c in shown if str(c.get("target", c.get("unit"))).startswith("#")],
        "item display name": [c for c in shown if c.get("item", "boots") not in item_ids],
        "lowercase ability": [c for c in shown if c.get("ability", "Q").islower()],
        "follow by role": [c for c in shown if isinstance(c.get("ally"), str)],
        "place_ward without kind": [
            c for c in shown if c["type"] == "place_ward" and "kind" not in c
        ],
    }
    assert all(conveniences.values()), conveniences
    assert "\u2014" not in action_format(team, catalog)  # no em dash


def odd_commands() -> Iterator[Any]:
    """Every command type with each key, in turn, given an odd value, and an unknown key."""
    odd: list[Any] = [None, True, 0, -1, 7, 2**32, 2**70, 1.5, 1e39, float("nan"), "", "x"]
    odd += ["#", "#abc", "#12", "q", "top", "Mid Lane", "blue haste camp", "Health Potion"]
    odd += [[], [1], [1, 2], [1, 2, 3], [1e39, 0], ["Q", "q", "x"], {}, {"type": "hold"}]
    templates: list[dict[str, Any]] = [
        {"type": "hold"},
        {"type": "move_to", "point": [100, 100]},
        {"type": "attack_unit", "target": 12, "cast": ["Q"]},
        {"type": "attack_move", "point": "top river"},
        {"type": "farm", "lane": "top"},
        {"type": "push", "lane": "mid"},
        {"type": "clear_camp", "camp": "red golem camp"},
        {"type": "take_objective", "objective": "titan"},
        {"type": "follow", "ally": "jungle"},
        {"type": "retreat"},
        {"type": "cast", "ability": "q", "unit": 3},
        {"type": "cast", "ability": "e", "point": [1, 2]},
        {"type": "flash", "point": [1, 2]},
        {"type": "smite", "target": "#3"},
        {"type": "heal"},
        {"type": "recall"},
        {"type": "buy", "item": "boots"},
        {"type": "sell", "item": "Boots"},
        {"type": "use_potion"},
        {"type": "level_up", "ability": "Q"},
        {"type": "place_ward", "point": "bot river", "kind": "sentry"},
        {"type": "ping", "point": [6000, 6000], "kind": "danger"},
    ]
    for template in templates:
        yield template
        for key in [*template, "pos"]:
            for value in odd:
                yield {**template, key: value}
    yield from odd


def test_any_decision_issues_without_raising(catalog: Catalog) -> None:
    """Whatever a reply holds, every command parsed from it is one `Engine.issue` takes."""
    commands = list(odd_commands())
    engines = [Engine(1) for _ in range(10)]
    read = errors = 0
    for command in commands:
        for decision_ in [{"standing_order": command}, {"actions": [command, command]}]:
            text = json.dumps(decision_)
            for seat in range(10):
                decision = parse_decision(text, seat, catalog)
                assert decision.valid
                issues_cleanly(engines[seat], seat, decision)
                read += (decision.standing_order is not None) + len(decision.actions)
                errors += len(decision.errors)
    # Both paths are well exercised (about 1,000 elements read and 56,000 errors).
    assert read > 500 and errors > 20_000


# The values each command key takes, as a model might write them: a point as a
# landmark, finer than the engine's 32-bit floats keep, and past 2**24, where they
# hold no odd integer.
KEY_VALUES: dict[str, list[Any]] = {
    "point": ["top river", [5333.3333, 4666.6667], [16777217, 33554435]],
    "target": ["#3"],
    "unit": [3],
    "cast": [["q", "e"]],
    "lane": ["Top"],
    "camp": ["blue haste camp"],
    "objective": ["ember"],
    "ally": ["jungle"],
    "ability": ["q"],
    "item": ["Health Potion"],
}
KIND_VALUES = {"place_ward": ["sentry"], "ping": ["danger"]}
ABSENT = object()


def command_forms() -> Iterator[tuple[str, dict[str, Any]]]:
    """Every command type, as a standing order or an action, with each of its keys'
    values, and each optional key absent or null too (cast never with both a unit and
    a point)."""
    for where, commands in (("standing_order", _ORDERS), ("actions", _ACTIONS)):
        for kind, keys in commands.items():
            choices = []
            for key, spec in keys.items():
                values = KIND_VALUES[kind] if key == "kind" else KEY_VALUES[key]
                choices.append([ABSENT, None, *values] if spec.optional else values)
            for chosen in itertools.product(*choices):
                form = {"type": kind}
                form |= {k: v for k, v in zip(keys, chosen, strict=True) if v is not ABSENT}
                if not (kind == "cast" and form.get("unit") and form.get("point")):
                    yield where, form


def test_every_parsed_command_is_the_one_the_engine_logs(catalog: Catalog) -> None:
    """A parsed command is in the canonical form the command log gives back, so a
    transcript's `issued` and the replay agree on every command a model can write."""
    forms = list(command_forms())
    for where, form in forms:
        decision = parse(catalog, {where: form if where == "standing_order" else [form]})
        assert decision.errors == [], form
        (command,) = [decision.standing_order] if where == "standing_order" else decision.actions
        assert command is not None
        engine = Engine(1)
        engine.issue(0, command, source="agent")
        (entry,) = engine.drain_command_log()
        assert entry["command"] == command, form
    assert {form["type"] for _, form in forms} == COMMAND_TYPES
    # The 3 points: move_to, attack_move, flash, and ping 3 each; place_ward 9 (its kind
    # absent, null, or given); cast 12 (its unit absent, null, or given, and its point
    # absent, null, or one of 3, but for a unit and a point both); attack_unit 3; the
    # other 14 types 1 each.
    assert len(forms) == 4 * 3 + 9 + 12 + 3 + 14


def test_large_mixed_decision(catalog: Catalog) -> None:
    """Good elements stand beside bad ones; the bad are dropped, each with its error."""
    actions: list[Any] = [
        {"type": "level_up", "ability": "q"},
        {"type": "buy", "item": "Boots"},
        {"type": "buy", "item": "excalibur"},
        "recall",
        {"type": "cast", "ability": "W", "unit": "#4"},
        {"type": "place_ward", "point": "Top River"},
        {"type": "ping", "point": [1, 2, 3], "kind": "danger"},
        {"type": "use_potion"},
        {"type": "heal"},
    ]
    text = "thinking {not this}\n" + json.dumps(
        {
            "standing_order": {"type": "push", "lane": "top"},
            "actions": actions,
            "chat": "Pushing top",
            "notes": "Buy boots next.",
            "plan": "ignored",
        }
    )
    river = catalog.landmark("top river")
    assert river is not None
    for seat in range(10):
        decision = parse_decision(text, seat, catalog)
        assert decision.standing_order == {"type": "push", "lane": "top"}
        assert decision.actions == [
            {"type": "level_up", "ability": "Q"},
            {"type": "buy", "item": "boots"},
            {"type": "cast", "ability": "W", "unit": 4},
            {"type": "place_ward", "point": list(river), "kind": "stealth"},
            {"type": "use_potion"},
        ]
        assert decision.errors == [
            'actions[2]: unknown item "excalibur"',
            'actions[3]: must be an object, got "recall"',
            "actions[6]: point must be [x, y] or a landmark name, got an array",
            "actions[8]: dropped 1 action, at most 8 are taken",
        ]
        assert (decision.chat, decision.notes) == ("Pushing top", "Buy boots next.")
        issues_cleanly(Engine(1), seat, decision)
