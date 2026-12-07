"""The text models read: the rendered observation, the system prompt, and the user message.

Golden files in `golden/` hold the exact text; `UPDATE_GOLDEN=1` rewrites them, and every
rewrite is reviewed by reading it.
"""

import difflib
import inspect
import math
import os
import re
from pathlib import Path
from typing import Any

import pytest

from moba_env import Engine
from moba_env.catalog import Catalog
from moba_env.llm import prompt
from moba_env.llm.actions import ACTION_FORMAT
from moba_env.llm.prompt import HistoryEntry, TurnInput, system_prompt, user_message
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


def test_enemy_ward_shows_its_id_and_hp(catalog: Catalog) -> None:
    """An enemy ward the team sees can be attacked, so it shows its id and HP; the
    team's own wards show where they give vision."""
    engine = Engine(1)
    assert engine.issue(5, {"type": "buy", "item": "sentry_ward"}) is None
    assert engine.issue(5, {"type": "move_to", "point": [6000, 6000]}) is None
    assert engine.issue(2, {"type": "move_to", "point": [5600, 5600]}) is None
    engine.advance(30 * 20)
    assert engine.issue(5, {"type": "place_ward", "point": [6000, 6000], "kind": "sentry"}) is None
    stealth = {"type": "place_ward", "point": [600, 1100], "kind": "stealth"}
    assert engine.issue(0, stealth) is None
    engine.advance(1)
    obs = engine.observe(0)
    me = obs["me"]["pos"]
    (sentry,) = [u for u in obs["units"] if u["team"] == "red" and u["kind"]["type"] == "ward"]
    lines = render_observation(obs, catalog).splitlines()
    wards = lines[lines.index("wards:") + 1 : lines.index("structures:")]
    assert wards == [
        f"blue: stealth (600, 1100) blue fountain d {round(math.dist(me, [600, 1100]))}",
        (
            f"red: #{sentry['id']} sentry hp 3/3 (6000, 6000) map center"
            f" d {round(math.dist(me, [6000, 6000]))}"
        ),
    ]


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
            assert "\u2014" not in text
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


@pytest.mark.parametrize("seat", [0, 7])
def test_system_prompt_matches_golden(catalog: Catalog, seat: int) -> None:
    text = system_prompt(seat, catalog, decision_interval=4.0, chat_enabled=True)
    assert_golden(f"system_prompt_seat{seat}.txt", text)


def words(text: str) -> list[str]:
    return re.findall(r"\w+|[^\w\s]", text)


def test_prompt_identical_for_any_model(catalog: Catalog) -> None:
    """No prompt function can tell which model fills a seat, and the system prompts of
    one role on the two teams differ only in the words that name the seat's team."""
    assert list(inspect.signature(system_prompt).parameters) == [
        "seat",
        "catalog",
        "decision_interval",
        "chat_enabled",
    ]
    assert list(inspect.signature(render_observation).parameters) == ["obs", "catalog"]
    assert list(inspect.signature(user_message).parameters) == ["turn", "catalog"]
    blue, red = (
        words(system_prompt(seat, catalog, decision_interval=4.0, chat_enabled=True))
        for seat in (0, 5)
    )
    changes = [
        (blue[i1:i2], red[j1:j2])
        for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, blue, red).get_opcodes()
        if op != "equal"
    ]
    assert changes == [(["0"], ["5"]), (["blue"], ["red"])]


def test_system_prompt_with_chat_off(catalog: Catalog) -> None:
    """With chat off the prompt says so in one line, in place of the chat rules."""
    on, off = (
        system_prompt(3, catalog, decision_interval=4.0, chat_enabled=chat).splitlines()
        for chat in (True, False)
    )
    removed = [line for line in on if line not in off]
    added = [line for line in off if line not in on]
    assert len(removed) == 1 and removed[0].startswith("Team chat:")
    assert added == ["Team chat is off for this match: a chat you write is dropped."]


def test_system_prompt_names_the_decision_interval(catalog: Catalog) -> None:
    for interval, shown in [(4.0, "every 4 game seconds"), (2.5, "every 2.5 game seconds")]:
        text = system_prompt(0, catalog, decision_interval=interval, chat_enabled=True)
        assert shown in text


def test_system_prompt_shows_what_the_format_refers_to(catalog: Catalog) -> None:
    """ACTION_FORMAT names landmarks, camps, items, seats, and roles without listing
    them: the system prompt lists them all, and ends with the format itself."""
    text = system_prompt(9, catalog, decision_interval=4.0, chat_enabled=True)
    lines = text.splitlines()
    assert text.endswith("\n" + ACTION_FORMAT)
    for lm in catalog.raw["landmarks"]:
        x, y = lm["pos"]
        assert any(line.startswith(f"{lm['name']} ({x:.0f}, {y:.0f})") for line in lines)
    for alias, name in catalog.raw["landmark_aliases"].items():
        assert any(line.startswith(name) and f'"{alias}"' in line for line in lines)
    for camp in catalog.raw["camps"]:
        assert camp["name"].endswith(" camp")
    for item in catalog.raw["items"]:
        assert any(line.startswith(f"{item['name']} {item['cost']:.0f}") for line in lines)
    for seat in catalog.raw["seats"]:
        assert f"seat {seat['seat']} {seat['role']} {seat['champion']}" in text
    for summoner in ("flash", "heal"):
        assert next(s for s in catalog.raw["summoners"] if s["name"] == summoner)["text"] in lines
    for ability in catalog.champion("mender")["abilities"]:
        assert ability["text"] in lines
    assert "\u2014" not in text and "\n\n" not in text


def test_system_prompt_states_the_rules_kit_text_leaves_out(catalog: Catalog) -> None:
    text = system_prompt(2, catalog, decision_interval=4.0, chat_enabled=True)
    for rule in [
        (
            "aimed at a point beyond its range is pulled back to its range in that direction"
            " (then into the map) and still cast"
        ),
        "aimed at a unit beyond its range is refused (out_of_range)",
        (
            "Cooldowns in the kit text are before ability haste;"
            " summoner spells (Flash, Smite, Heal) ignore haste."
        ),
    ]:
        assert text.count(rule) == 1, rule


def test_other_champions_are_brief(catalog: Catalog) -> None:
    """Every other champion's abilities are shown without their cost sentence."""
    text = system_prompt(0, catalog, decision_interval=4.0, chat_enabled=True)
    for champion in catalog.raw["champions"]:
        for ability in champion["abilities"]:
            if champion["name"] == "gravel":
                assert ability["text"] in text
                continue
            assert ability["text"] not in text
            # "Name (Q): aim. Cooldown 10/9 s, mana 40. Effect." loses its middle sentence.
            head, cost = ability["text"].split(" Cooldown ", 1)
            assert ", mana " in cost.split(". ", 1)[0]
            assert f"{head} {cost.split('. ', 1)[1]}" in text.splitlines()


def test_rules_are_written_for_this_balance_and_map(catalog: Catalog) -> None:
    """The rules quote numbers the catalog does not carry (tower range, recall time, gold,
    wards...): a new balance or map version must have them checked and this bumped."""
    assert (catalog.raw["balance_version"], catalog.raw["map_version"]) == (
        prompt.RULES_BALANCE_VERSION,
        prompt.RULES_MAP_VERSION,
    )


def full_turn(obs: dict[str, Any]) -> TurnInput:
    return TurnInput(
        obs=obs,
        notes="Red jungler started bot. Ward top river at 2:00.\nBuy boots on first recall.",
        history=[
            HistoryEntry(
                game_secs=82.0,
                decision='{"standing_order": {"type": "push", "lane": "top"}}',
                results=["standing_order: accepted"],
            ),
            HistoryEntry(
                game_secs=86.0,
                decision="invalid: reply cut off inside a JSON object",
                results=[],
            ),
        ],
        results=[
            "actions[0] level_up Q: accepted",
            "actions[1] buy boots: rejected, not_in_shop",
            'actions[2]: unknown item "sword"',
        ],
        chat=[(1, "Boars done, coming top for a gank at 1:50"), (4, 'bot is 2v2,\n"even"')],
    )


def test_user_message_matches_golden(
    catalog: Catalog, observations: dict[str, dict[str, Any]]
) -> None:
    assert_golden("user_message.txt", user_message(full_turn(observations["seat0_1m30s"]), catalog))


def test_user_message_parts_in_order(
    catalog: Catalog, observations: dict[str, dict[str, Any]]
) -> None:
    """Notes, history oldest first, the last decision's results, chat, then the
    observation; an empty part leaves no line."""
    obs = observations["seat0_1m30s"]
    text = user_message(full_turn(obs), catalog)
    marks = [
        "Red jungler started bot",
        "1:22 ",
        "1:26 invalid",
        "not_in_shop",
        "seat 1 blue jungle thorn",
        "seat 4 blue support mender",
        render_observation(obs, catalog),
    ]
    assert [text.index(mark) for mark in marks] == sorted(text.index(mark) for mark in marks)
    assert text.endswith(render_observation(obs, catalog))
    # A chat message stays on its own line, quoted.
    assert 'seat 4 blue support mender: "bot is 2v2,\\n\\"even\\""' in text.splitlines()
    empty = TurnInput(obs=obs, notes=None, history=[], results=[], chat=[])
    assert user_message(empty, catalog) == render_observation(obs, catalog)
    assert user_message(TurnInput(obs, "", [], [], []), catalog) == render_observation(obs, catalog)
