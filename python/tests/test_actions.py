"""The catalog's name lookups and the decision parser: what a model's reply becomes."""

import pytest

from moba_env import Engine
from moba_env.catalog import Catalog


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
