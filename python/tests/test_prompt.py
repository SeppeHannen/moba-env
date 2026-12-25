"""The text models read: the rendered observation, the system prompt, and the user message.

Golden files in `golden/` hold the exact text; `UPDATE_GOLDEN=1` rewrites them, and every
rewrite is reviewed by reading it.
"""

import copy
import difflib
import inspect
import itertools
import json
import math
import os
import re
from collections.abc import Iterator
from dataclasses import replace
from pathlib import Path
from typing import Any

import pytest

from moba_env import Engine
from moba_env.catalog import Catalog
from moba_env.llm import prompt, render
from moba_env.llm.actions import MAX_CHAT_CHARS, action_format, example_decisions
from moba_env.llm.prompt import HistoryEntry, TurnInput, system_prompt, user_message
from moba_env.llm.render import NEAR_STRUCTURE, clock, num, render_observation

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


def test_score_counts_one_in_the_singular(
    catalog: Catalog, observations: dict[str, dict[str, Any]]
) -> None:
    obs = copy.deepcopy(observations["seat0_1m30s"])
    obs["score"]["teams"][0].update(kills=1, structures_destroyed=1, ember_stacks=1)
    obs["score"]["teams"][1].update(kills=2, structures_destroyed=3, ember_stacks=4)
    assert render_observation(obs, catalog).splitlines()[0] == (
        "time 1:30; score blue: 1 kill, 1 structure destroyed, 1 ember stack;"
        " red: 2 kills, 3 structures destroyed, 4 ember stacks"
    )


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
    # This seed includes a barracks respawn before core destruction under rules v2.
    engine = Engine(2, bot_seats=range(10))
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
    text = system_prompt(seat, catalog, decision_interval=4.0, chat_readers=4)
    assert_golden(f"system_prompt_seat{seat}.txt", text)


def test_death_rule_says_a_respawned_champion_holds(catalog: Catalog) -> None:
    """Leaving the standing order out keeps the current one, but a death ends it, so
    the rules say so."""
    engine = Engine(7, bot_seats=range(1, 10))
    assert engine.issue(0, {"type": "push", "lane": "top"}) is None
    died = False
    while not (died and engine.observe(0)["me"]["respawn_secs"] is None):
        engine.advance(20)
        died = died or engine.observe(0)["me"]["respawn_secs"] is not None
        assert engine.tick < 300 * 20, "seat 0 did not die and respawn in 5 minutes"
    assert engine.observe(0)["me"]["order"] == {"type": "hold"}
    text = system_prompt(0, catalog, decision_interval=4.0, chat_readers=4)
    assert "after 15:00, with its standing order reset to hold. While dead" in text


def words(text: str) -> list[str]:
    return re.findall(r"\w+|[^\w\s]", text)


def test_prompt_identical_for_any_model(catalog: Catalog) -> None:
    """No prompt function can tell which model fills a seat, and the system prompts of
    one role on the two teams differ only in the words that name the seat's team and in
    the decision examples, each team's written for its own side of the map: Red's are
    Blue's mirrored, their points reflected and the team words in their names swapped."""
    assert list(inspect.signature(system_prompt).parameters) == [
        "seat",
        "catalog",
        "decision_interval",
        "chat_readers",
    ]
    assert list(inspect.signature(render_observation).parameters) == ["obs", "catalog"]
    assert list(inspect.signature(user_message).parameters) == ["turn", "catalog"]
    blue, red = (
        system_prompt(seat, catalog, decision_interval=4.0, chat_readers=4).splitlines()
        for seat in (0, 5)
    )
    examples = {
        team: [json.dumps(example) for example in example_decisions(team, catalog)]
        for team in ("blue", "red")
    }
    assert examples["blue"] != examples["red"]
    # The examples come last, after the line that says whom they are written for.
    n = len(examples["blue"])
    assert (blue[-n:], red[-n:]) == (examples["blue"], examples["red"])
    assert (
        blue[-n - 1]
        == red[-n - 1]
        == (
            "Examples, written for your team's top laner at the start;"
            " use points and names that fit you:"
        )
    )
    changes = [(words(b), words(r)) for b, r in zip(blue[:-n], red[:-n], strict=True) if b != r]
    assert len(changes) == 1
    (b, r) = changes[0]
    edits = [
        (b[i1:i2], r[j1:j2])
        for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, b, r).get_opcodes()
        if op != "equal"
    ]
    assert edits == [(["0"], ["5"]), (["blue"], ["red"])]


def test_system_prompt_with_chat_off(catalog: Catalog) -> None:
    """With no teammate to read it chat is off, and the prompt says so in one line, in
    place of the chat rules."""
    on, off = (
        system_prompt(3, catalog, decision_interval=4.0, chat_readers=readers).splitlines()
        for readers in (4, 0)
    )
    removed = [line for line in on if line not in off]
    added = [line for line in off if line not in on]
    assert len(removed) == 1 and removed[0].startswith("Team chat:")
    assert len(added) == 1 and added[0].startswith(
        "Team chat is off for this match: a chat you write is dropped."
    )
    assert "do not see your standing order or notes" in added[0]
    assert "pings are how plans are shared" in added[0]
    assert "Teammates do not see your standing order or notes" in removed[0]


def test_system_prompt_names_the_decision_interval(catalog: Catalog) -> None:
    for interval, shown in [(4.0, "every 4 game seconds"), (2.5, "every 2.5 game seconds")]:
        text = system_prompt(0, catalog, decision_interval=interval, chat_readers=4)
        assert shown in text


def test_system_prompt_shows_what_the_format_refers_to(catalog: Catalog) -> None:
    """The decision format names landmarks, camps, items, seats, and roles without listing
    them: the system prompt lists them all, and ends with the format itself, as the
    seat's team reads it."""
    text = system_prompt(9, catalog, decision_interval=4.0, chat_readers=4)
    lines = text.splitlines()
    assert text.endswith("\n" + action_format("red", catalog))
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
    text = system_prompt(2, catalog, decision_interval=4.0, chat_readers=4)
    for rule in [
        (
            "aimed at a point beyond its range is pulled back to its range in that direction"
            " (then into the map) and still cast"
        ),
        (
            "a ward point beyond its placement range, and an ability or Smite aimed at a unit"
            " beyond its range, are refused (out_of_range)"
        ),
        (
            "Cooldowns in the kit text are before ability haste;"
            " summoner spells (Flash, Smite, Heal) ignore haste."
        ),
    ]:
        assert text.count(rule) == 1, rule


def test_orders_say_what_the_controller_does(catalog: Catalog) -> None:
    """Each order as crates/moba-core/src/controller carries it out: take_objective smites
    only a kill (smite_if_lethal), push hits the wave between last hits (wave_target),
    farm steps out of tower reach but never away from champions, and clear_camp ends
    once the team sees the camp empty."""
    text = system_prompt(1, catalog, decision_interval=4.0, chat_readers=4)
    for rule in [
        (
            "take_objective heads for the ember or titan pit and fights the objective once"
            " your team sees it; if you have Smite, it smites the objective when Smite is"
            " ready and would kill it."
        ),
        "it never backs off from enemy champions.",
        (
            "push does the same, and between last hits attacks enemy minions too, then"
            " vulnerable enemy structures once no enemy minion is in reach, a tower only"
            " while your minions take its shots."
        ),
        (
            "clear_camp fights a camp's monsters until your team sees the camp empty; it walks"
            " to a camp out of sight whether it is up or not."
        ),
    ]:
        assert text.count(rule) == 1, rule
    assert "with Smite when it is in range" not in text


def test_other_champions_are_brief(catalog: Catalog) -> None:
    """Every other champion's abilities are shown without their cost sentence."""
    text = system_prompt(0, catalog, decision_interval=4.0, chat_readers=4)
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


NUMBER = re.compile(r"\d+(?:[.:]\d+)?")
# Words that would quote a count the catalog gives.
NUMBER_WORDS = re.compile(
    r"\b(?:two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|twenty|half|twice"
    r"|double|triple)\b",
    re.IGNORECASE,
)


def leaves(value: Any) -> list[float]:
    """Every number in `value`, through nested dicts and lists."""
    if isinstance(value, dict):
        return [x for v in value.values() for x in leaves(v)]
    if isinstance(value, list):
        return [x for v in value for x in leaves(v)]
    return [value] if isinstance(value, int | float) and not isinstance(value, bool) else []


def moved(value: Any, offsets: Iterator[int]) -> Any:
    """`value` with every number in it moved by an offset of its own (ints stay ints)."""
    if isinstance(value, dict):
        return {k: moved(v, offsets) for k, v in value.items()}
    if isinstance(value, list):
        return [moved(v, offsets) for v in value]
    if isinstance(value, int | float) and not isinstance(value, bool):
        return value + next(offsets)
    return value


def rule_numbers(raw: dict[str, Any]) -> set[str]:
    """Every number the rules may print, from the catalog `raw`: each rules value, the map
    size, the time cap, and the structure distance as printed, as a percentage, and as
    m:ss of seconds or of minutes; the two products the text states (the tower ramp's
    full step, step times steps, and the blessed recall, recall time times the titan
    factor); and the ranks each slot's `rank_levels` counts."""
    rules = raw["rules"]
    printed = set()
    for v in [*leaves(rules), raw["map_size"], raw["max_game_secs"], NEAR_STRUCTURE]:
        printed |= {num(v), num(abs(v) * 100), clock(v), clock(v * 60)}
    st, co, ju = rules["structures"], rules["controller"], rules["jungle"]
    printed.add(num(st["tower_ramp_step"] * st["tower_ramp_max"] * 100))
    printed.add(num(co["recall_secs"] * ju["titan_recall_factor"]))
    return printed | rank_numbers(raw)


def rank_numbers(raw: dict[str, Any]) -> set[str]:
    levels = raw["rules"]["levels"]["rank_levels"]
    return {str(rank) for ranks in levels for rank in range(1, len(ranks) + 1)}


def rules_text(raw: dict[str, Any]) -> str:
    text = system_prompt(0, Catalog(raw), decision_interval=4.0, chat_readers=4)
    return text.split("\nRules:\n")[1].split("\nYour champion:")[0]


def test_every_rule_number_comes_from_the_catalog(catalog: Catalog) -> None:
    """Every number the rules print is a catalog value or one the text derives from them,
    and none is typed in: with every catalog number moved, the only numbers left as they
    were are the ranks, which count list entries, and the structure distance the
    renderer sets."""
    offsets = itertools.count(100_001, 2)
    shifted = copy.deepcopy(catalog.raw)
    shifted["rules"] = moved(shifted["rules"], offsets)
    shifted["map_size"] += next(offsets)
    shifted["max_game_secs"] += next(offsets)
    texts = [rules_text(raw) for raw in (catalog.raw, shifted)]
    for raw, text in zip((catalog.raw, shifted), texts, strict=True):
        assert NUMBER_WORDS.search(text) is None, text
        assert set(NUMBER.findall(text)) <= rule_numbers(raw), set(NUMBER.findall(text)) - (
            rule_numbers(raw)
        )
    # The Levels line counts list entries (its ranks), so it keeps its small numbers; every
    # other line keeps only the structure distance, which the renderer sets.
    without_levels = [
        "\n".join(line for line in text.splitlines() if not line.startswith("Levels:"))
        for text in texts
    ]
    kept = set(NUMBER.findall(without_levels[0])) & set(NUMBER.findall(without_levels[1]))
    assert kept <= {num(NEAR_STRUCTURE)}, kept


def test_system_prompt_counts_the_seats(catalog: Catalog) -> None:
    """The team size, the seat count, and the teammates come from the catalog's seats."""
    text = system_prompt(3, catalog, decision_interval=4.0, chat_readers=4)
    assert text.startswith("You are seat 3 in a 5v5 MOBA: blue bot, playing quill.\n")
    assert "all 10 seats decide at once" in text
    assert "read by your 4 teammates at their next decision" in text
    assert NUMBER_WORDS.search(text.split("\nYour champion:")[0]) is None


@pytest.mark.parametrize("readers", [1, 3])
def test_system_prompt_counts_the_chat_readers(catalog: Catalog, readers: int) -> None:
    """Fewer teammates than all read chat when the others are bots, and the prompt says
    how many; only that line changes."""
    text = system_prompt(3, catalog, decision_interval=4.0, chat_readers=readers)
    every = system_prompt(3, catalog, decision_interval=4.0, chat_readers=4)
    assert f"read by {readers} of your 4 teammates at their next decision" in text
    changed = [line for line in text.splitlines() if line not in every.splitlines()]
    assert len(changed) == 1 and changed[0].startswith("Team chat:")


def test_system_prompt_states_the_time_cap() -> None:
    catalog = Catalog(Engine(1, max_game_secs=1530).catalog())
    text = system_prompt(0, catalog, decision_interval=4.0, chat_readers=4)
    assert "At the time cap, 25:30, more structures destroyed wins" in text


def test_you_line_shows_the_xp_to_the_next_level(
    catalog: Catalog, observations: dict[str, dict[str, Any]]
) -> None:
    """The xp still needed rounds up; at the top level the line says so instead."""
    levels = catalog.raw["rules"]["levels"]
    obs = copy.deepcopy(observations["seat0_1m30s"])
    obs["me"].update(level=5, xp=10.5)
    needed = math.ceil(levels["xp_to_next"][4] - 10.5)
    assert f", level 5, {needed} xp to level 6, " in render_observation(obs, catalog)
    obs["me"].update(level=levels["max_level"], xp=0.0)
    you = render_observation(obs, catalog).splitlines()[2]
    assert f", level {levels['max_level']}, max level, " in you
    assert " xp" not in you


# A chat past the limit, which the parser cuts.
LONG_CHAT = (
    "Their top has no flash and their jungler showed bot at 1:10, so come top through the"
    " river bush and we dive the outer tower together when the next wave lands; if their mid"
    " goes missing, ping and we back off to farm."
)


def full_turn(obs: dict[str, Any]) -> TurnInput:
    return TurnInput(
        obs=obs,
        notes="Red jungler started bot. Ward top river at 2:00.\nBuy boots on first recall.",
        history=[
            HistoryEntry(
                game_secs=78.0,
                decision='{"standing_order": {"type": "push", "lane": "top"}}',
                results=["push top: accepted"],
            ),
            HistoryEntry(
                game_secs=82.0,
                decision="invalid: reply cut off inside a JSON object",
                results=[],
            ),
            HistoryEntry(
                game_secs=86.0,
                decision=(
                    '{"actions": [{"type": "level_up", "ability": "Q"},'
                    ' {"type": "buy", "item": "boots"}],'
                    f' "chat": "{LONG_CHAT[:MAX_CHAT_CHARS]}"}}'
                ),
                results=[
                    "level_up Q: accepted",
                    "buy boots: rejected, not_in_shop",
                    'actions[2]: unknown item "sword"',
                    f"chat: cut to {MAX_CHAT_CHARS} characters",
                ],
            ),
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
    """Notes, history oldest first, chat, then the observation; an empty part leaves no
    line."""
    obs = observations["seat0_1m30s"]
    text = user_message(full_turn(obs), catalog)
    marks = [
        "Red jungler started bot",
        "1:18 ",
        "1:22 invalid",
        "1:26 ",
        "seat 1 blue jungle thorn",
        "seat 4 blue support mender",
        render_observation(obs, catalog),
    ]
    assert [text.index(mark) for mark in marks] == sorted(text.index(mark) for mark in marks)
    assert text.endswith(render_observation(obs, catalog))
    # A chat message stays on its own line, quoted.
    assert 'seat 4 blue support mender: "bot is 2v2,\\n\\"even\\""' in text.splitlines()
    empty = TurnInput(obs=obs, notes=None, history=[], chat=[])
    assert user_message(empty, catalog) == render_observation(obs, catalog)
    assert user_message(TurnInput(obs, "", [], []), catalog) == render_observation(obs, catalog)


def test_dropped_chat_and_events_are_noted_before_the_chat(
    catalog: Catalog, observations: dict[str, dict[str, Any]]
) -> None:
    """A message that leaves out older chat or events says so, once, after the history."""
    obs = observations["seat0_1m30s"]
    turn = full_turn(obs)
    lines = user_message(replace(turn, dropped_since=252.0), catalog).splitlines()
    note = "older chat and events since 4:12 were dropped"
    assert lines.count(note) == 1
    assert lines[lines.index(note) + 1] == "team chat since your last decision:"
    assert lines[lines.index(note) - 1].startswith("1:26 ")
    assert note not in user_message(turn, catalog)
    alone = user_message(TurnInput(obs, None, [], [], dropped_since=0.0), catalog)
    assert alone == "older chat and events since 0:00 were dropped\n" + render_observation(
        obs, catalog
    )


def test_each_decision_shows_once_with_what_came_of_it(
    catalog: Catalog, observations: dict[str, dict[str, Any]]
) -> None:
    """The previous decision is the newest history entry, its results beside it on its
    own line; no other line reports results."""
    text = user_message(full_turn(observations["seat0_1m30s"]), catalog)
    lines = text.splitlines()
    header = lines.index("your recent decisions and results, oldest first:")
    entries = lines[header + 1 : header + 4]
    assert [line.split(" ", 1)[0] for line in entries] == ["1:18", "1:22", "1:26"]
    assert entries[0].endswith(" -> push top: accepted")
    assert entries[1] == "1:22 invalid: reply cut off inside a JSON object"
    assert entries[2].endswith(
        " -> level_up Q: accepted; buy boots: rejected, not_in_shop; actions[2]: unknown item"
        f' "sword"; chat: cut to {MAX_CHAT_CHARS} characters'
    )
    assert sum("not_in_shop" in line for line in lines) == 1
    assert not any("results of" in line for line in lines)
    assert len(lines[header]) < 60


def test_epic_lines_name_the_gold_and_xp_each_member_gets(catalog: Catalog) -> None:
    """Ember and Titan pay their gold and their experience to every member of the team."""
    ju = catalog.raw["rules"]["jungle"]
    text = rules_text(catalog.raw)
    (line,) = [x for x in text.splitlines() if x.startswith("Ember (ember pit)")]
    ember, titan = line.split(" Titan (titan pit)")
    assert f"{num(ju['ember_gold'])} gold and {num(ju['ember_xp'])} experience to each member" in (
        ember
    )
    assert f"each member {num(ju['titan_gold'])} gold and {num(ju['titan_xp'])} experience," in (
        titan
    )


def test_rules_wording_matches_the_engine(catalog: Catalog) -> None:
    """The leash is measured from the monsters' camp; farm waits behind the front minion;
    wards, the fountain, and shared experience count from the center; spelling is American."""
    text = system_prompt(0, catalog, decision_interval=4.0, chat_readers=4)
    assert f"drawn {num(catalog.raw['rules']['jungle']['leash_range'])} from their camp." in text
    assert "farm waits in the lane a little behind your front minion" in text
    assert "farm goes to the lane's front" not in text
    assert "Ward placement, the fountain, and shared experience count from your center" in text
    assert "centre" not in text.lower()


def test_range_rule_says_a_far_ward_point_is_refused(catalog: Catalog) -> None:
    """A ward point beyond placement range is refused, not pulled back like an ability's."""
    engine = Engine(1)
    place = {"type": "place_ward", "kind": "stealth"}
    far = [
        engine.observe(0)["me"]["pos"][0] + 2 * catalog.raw["rules"]["vision"]["ward_place_range"],
        740,
    ]
    assert engine.issue(0, {**place, "point": far}) == "out_of_range"
    rule = next(
        line
        for line in system_prompt(0, catalog, decision_interval=4.0, chat_readers=4).splitlines()
        if line.startswith("Range:")
    )
    assert "a ward point beyond its placement range" in rule
    assert "are refused (out_of_range)" in rule


def test_one_pct_helper() -> None:
    """`pct` lives in render and prompt uses that one."""
    assert prompt.pct is render.pct
    assert not hasattr(prompt, "_pct") and not hasattr(render, "_pct")
