"""The text models read: the rendered observation, the system prompt, and the user message.

Golden files in `golden/` hold the exact text; `UPDATE_GOLDEN=1` rewrites them, and every
rewrite is reviewed by reading it.
"""

import os
import re
from pathlib import Path
from typing import Any

import pytest

from moba_env import Engine
from moba_env.catalog import Catalog
from moba_env.llm.render import render_observation

GOLDEN = Path(__file__).parent / "golden"


def assert_golden(name: str, text: str) -> None:
    path = GOLDEN / name
    if os.environ.get("UPDATE_GOLDEN") == "1":
        GOLDEN.mkdir(exist_ok=True)
        path.write_text(text + "\n", encoding="utf-8")
    assert text + "\n" == path.read_text(encoding="utf-8")


@pytest.fixture(scope="module")
def catalog() -> Catalog:
    return Catalog(Engine(1).catalog())


@pytest.fixture(scope="module")
def observations() -> dict[str, dict[str, Any]]:
    """Seed 1, all bots: seat 0 at 1:30 and seat 7 at 10:00."""
    engine = Engine(1, bot_seats=range(10))
    engine.advance(90 * 20)
    seat0 = engine.observe(0)
    engine.advance((600 - 90) * 20)
    return {"seat0_1m30s": seat0, "seat7_10m00s": engine.observe(7)}


@pytest.mark.parametrize("name", ["seat0_1m30s", "seat7_10m00s"])
def test_observation_matches_golden(
    catalog: Catalog, observations: dict[str, dict[str, Any]], name: str
) -> None:
    assert_golden(f"observation_{name}.txt", render_observation(observations[name], catalog))


def test_render_is_deterministic(catalog: Catalog) -> None:
    texts = []
    for _ in range(2):
        engine = Engine(1, bot_seats=range(10))
        engine.advance(300 * 20)
        texts += [render_observation(engine.observe(seat), catalog) for seat in (2, 8)]
    assert texts[:2] == texts[2:]
    assert texts[0] != texts[1]


def test_allies_show_no_order(catalog: Catalog) -> None:
    engine = Engine(1)
    assert engine.issue(0, {"type": "farm", "lane": "top"}) is None
    assert engine.issue(1, {"type": "clear_camp", "camp": "blue golem camp"}) is None
    assert engine.issue(5, {"type": "push", "lane": "mid"}) is None
    engine.advance(20)
    text = render_observation(engine.observe(0), catalog)
    assert text.count("order") == 1
    assert "order: farm top" in text.splitlines()
    assert "clear_camp" not in text and "push" not in text
    assert "order: clear_camp blue golem camp" in render_observation(engine.observe(1), catalog)


IDS = re.compile(r"#(\d+)")
# Only command types keep their snake_case names in the text, as orders show them.
SNAKE = re.compile(r"\w+_\w+")
ORDER_TYPES = {"move_to", "attack_unit", "attack_move", "clear_camp", "take_objective"}


def observed_ids(obs: dict[str, Any]) -> set[int]:
    """The ids `obs` shows, with the target of the seat's own order, which may have left
    sight."""
    groups = [[obs["me"]], obs["allies"], obs["enemies"], obs["units"], obs["structures"]]
    target = obs["me"]["order"].get("target")
    return {unit["id"] for group in groups for unit in group} | {target} - {None}


def test_render_reads_every_state_of_a_game(catalog: Catalog) -> None:
    """Every observation of a whole game renders as compact lines that name only units
    the seat's team sees, and every kind of status, event, and state shows up."""
    engine = Engine(1, bot_seats=range(10))
    seen = ""
    while engine.outcome is None:
        since = engine.tick
        engine.advance(80)
        for seat in range(10):
            obs = engine.observe(seat, since=since)
            text = render_observation(obs, catalog)
            lines = text.split("\n")
            assert all(line.strip() == line and line for line in lines), text
            assert "—" not in text
            assert {int(i) for i in IDS.findall(text)} <= observed_ids(obs)
            assert not any(t in text for t in ["None", "[", "{"]), text
            assert set(SNAKE.findall(text)) <= ORDER_TYPES, text
            seen += text
    for phrase in [
        "dead, back in",
        "recalling, home in",
        "slowed",
        "rooted",
        "stunned",
        "shield",
        "burning",
        "revealed",
        "healing",
        "haste buff",
        "fury buff",
        "titan blessing",
        "next attack",
        "attack speed",
        "killed seat",
        "tower destroyed by",
        "ember spawned",
        "killed ember",
        "barracks respawned",
        "pinged",
        "super",
        "siege",
        "vulnerable",
        "barracks down, back",
        "R ready",
        "not in sight",
    ]:
        assert phrase in seen, phrase
