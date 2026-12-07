"""The catalog's name lookups and the decision parser: what a model's reply becomes."""

import time

import pytest

from moba_env import Engine
from moba_env.catalog import Catalog
from moba_env.llm.actions import extract_last_json_object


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
    assert time.perf_counter() - started < 1.0
