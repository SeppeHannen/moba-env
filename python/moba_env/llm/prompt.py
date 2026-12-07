"""What each seat's model reads: the system prompt, and the user message of each turn.

Every seat gets the same scaffold: nothing here takes or depends on which model fills a
seat, and two seats of one role differ only in the words naming their team.
"""

import json
import re
from dataclasses import dataclass
from typing import Any

from moba_env.catalog import Catalog
from moba_env.llm.actions import ACTION_FORMAT, MAX_CHAT_CHARS
from moba_env.llm.render import (
    NEAR_STRUCTURE,
    TEAMS,
    champion_tag,
    clock,
    mods_text,
    num,
    render_observation,
)

# The rules below quote numbers the catalog does not carry (tower range, gold, recall,
# wards, respawn, camps...), as balance and map these versions define them.
# `test_rules_are_written_for_this_balance_and_map` fails when either changes: check the
# rules against the new numbers, then bump these.
RULES_BALANCE_VERSION = 5
RULES_MAP_VERSION = 1

_RULES = [
    (
        "Map: {size} by {size}, x to the right and y up. Blue's base is bottom-left, red's"
        " top-right. Top lane runs up the left edge and along the top edge, mid lane along"
        " the diagonal between the bases, bot lane along the bottom edge and up the right"
        " edge. The river crosses from top-left to bottom-right through the map center, the"
        " titan pit in its upper half and the ember pit in its lower half. Each team's jungle"
        " is the two quadrants between its lanes and the river."
    ),
    (
        "Structures: each lane has three towers per team (outer, inner, base), then a"
        " barracks; behind them stand two core towers and the core. A structure takes damage"
        " only while vulnerable: a tower once the one before it in its lane is down, a"
        " barracks once its lane's base tower is down, the core towers while any barracks of"
        " their team is down, the core once both core towers are down. Destroy the enemy core"
        " to win. A destroyed barracks comes back 4:00 later; while it is down, the other"
        " team's waves in its lane each bring a super minion. At the time cap, more"
        " structures destroyed wins, then more gold earned."
    ),
    (
        "Towers shoot enemies within 775: first an enemy champion in range that hit a"
        " champion of the tower's team in range in the last 2 s, else the tower's current"
        " target, else the nearest enemy minion, else the nearest enemy champion. Each"
        " further shot in a row at a champion deals 40% more, up to +120%."
    ),
    (
        "Your fountain restores 10% of max HP and mana per second within 600 of it; the enemy"
        " fountain kills within about a second. You buy and sell only in your fountain or"
        " while dead; selling refunds 70%."
    ),
    (
        "Minions: every 30 s from 0:45 a wave leaves each base in every lane: 3 melee and 2"
        " casters, and a siege minion every 3rd wave (every 2nd from 20:00). They walk their"
        " lane and attack enemies near them, first an enemy champion that hit a champion of"
        " their team nearby in the last 2 s."
    ),
    (
        "Gold: 500 at the start, 3 per second from 1:00, the last hit on an enemy minion"
        " (melee 26, caster 16, siege 75, super 80), 500 for a champion kill and 150 split"
        " among its assists, and 150 for a tower and 50 for a barracks to every member of the"
        " team. Experience comes from enemy minions dying within 1400 of you (65% each when"
        " two or more champions share it) and from kills."
    ),
    (
        "Levels: each level up to 18 gives a skill point. Q, W, and E rank up to 5, never"
        " above half your level rounded up; R ranks up at levels 6, 11, and 16."
    ),
    (
        "Death: a champion respawns in its fountain after 4 + 2.5 x level seconds, 1% longer"
        " per minute after 15:00. While dead you can only buy, sell, level up, and ping."
    ),
    (
        "Recall: 8 s of standing still (4 s with the titan blessing), then you are in your"
        " fountain. Damage, a cast or summoner spell, or any new standing order but hold"
        " cancels it, so while recalling leave standing_order out or send hold."
    ),
    (
        "Vision: you see what your team sees. Champions see 1100, minions 800, towers 1200,"
        " wards 900; walls block sight and monsters give none. A unit in a bush is seen only"
        " from inside that bush; a champion in a bush that hits an enemy champion is revealed"
        " for 1 s."
    ),
    (
        "Wards are placed within 600 of you and die to 3 basic attacks. Stealth wards come"
        " from your trinket: 2 charges, one back every 120 s; each lasts 90 s, at most 3 of"
        " yours stand (another removes the oldest), and the enemy sees them only within 900"
        " of its sentry wards. Sentry wards are bought: the enemy sees them, they last until"
        " killed, one of yours stands at a time, and they reveal enemy stealth wards within"
        " 900."
    ),
    (
        "Jungle camps spawn at 1:15; a small camp respawns 2:15 after it is cleared, a buff"
        " camp 5:00. The haste camp's killer gets +20 ability haste and +50% mana regen for"
        " 120 s; the fury camp's killer gets basic attacks that burn (12 true damage per"
        " second for 3 s) and slow 10%, for 120 s. Each monster pays its killer gold and"
        " experience. Monsters fight back, and go home fully healed when drawn 700 from it."
    ),
    (
        "Ember (ember pit) spawns at 5:00 and 5:00 after each death; each kill gives the"
        " killing team a lasting +5% damage dealt, up to 4 stacks, and 50 gold to each member."
        " Titan (titan pit) spawns at 20:00 and 6:00 after each death; its kill gives each"
        " member 300 gold and each living member the titan blessing for 180 s: +30 ad, +45 ap,"
        " recall halved, and allied minions within 900 deal 50% more damage and take 40% less."
        " Both are strong enough to need several champions."
    ),
    (
        "Damage: armor reduces physical damage and mr magic damage, by the factor"
        " 100 / (100 + resist); true damage is not reduced. Ability haste multiplies"
        " cooldowns by 100 / (100 + haste). Cooldowns in the kit text are before ability"
        " haste; summoner spells (Flash, Smite, Heal) ignore haste."
    ),
    (
        "Range: an ability or Flash aimed at a point beyond its range is pulled back to its"
        " range in that direction (then into the map) and still cast; an ability or Smite"
        " aimed at a unit beyond its range is refused (out_of_range). Range to a unit counts"
        " from edge to edge, so it reaches a little past the centre distance d you are shown."
    ),
    (
        "Orders: hold stays and attacks enemies in attack range. farm goes to the lane's"
        " front, last-hits enemy minions, stays behind your minions, and keeps out of tower"
        " shots while no allied minion takes them; it never retreats on its own. push does"
        " the same and also attacks enemy structures while your minions take the tower's"
        " shots. clear_camp fights a camp until it is cleared. take_objective fights the"
        " ember or titan, with Smite when it is in range if you have it. attack_unit chases"
        " a visible enemy until it dies or is out of sight 1 s, casting its listed abilities"
        " as they come up. attack_move moves, fighting enemies within 700 on the way. follow"
        " stays near an ally and attacks what it attacks. retreat goes to the nearest allied"
        " tower nearer your fountain, then to the fountain."
    ),
    (
        "A refused order or action changes nothing (your standing order stays) and its"
        " reason is reported next turn."
    ),
    (
        "The observation: positions are (x, y) with the nearest landmark, d is the distance"
        " from you (for structures, shown within {near}), units are #id, times are game time."
        " Minions and monsters come in groups by place, each with one position and distance."
    ),
]

# Consumables give no stats; what each does.
_CONSUMABLES = {
    "health_potion": "use_potion restores 120 HP over 15 s",
    "sentry_ward": "placed with place_ward kind sentry",
}

# An ability text's cost sentence: " Cooldown 10/9/8/7/6 s, mana 40."
_COST = re.compile(r" Cooldown [\d./]+ s, mana [\d./]+\.")


def _champion_header(champion: dict[str, Any]) -> str:
    reach = "ranged" if champion["ranged"] else "melee"
    base = champion["base"]
    return (
        f"{champion['name']}, {champion['role']}, {reach}, attack range"
        f" {num(base['attack_range'])}, move speed {num(base['move_speed'])}"
    )


def _seats(catalog: Catalog) -> str:
    teams = [
        f"{team}: "
        + ", ".join(
            f"seat {s['seat']} {s['role']} {s['champion']}"
            for s in catalog.raw["seats"]
            if s["team"] == team
        )
        for team in TEAMS
    ]
    return "Seats: " + "; ".join(teams) + "."


def _item(item: dict[str, Any]) -> str:
    stack = f", stacks to {item['max_stack']}" if item["max_stack"] > 1 else ""
    effect = _CONSUMABLES.get(item["id"]) or mods_text(item["mods"])
    return f"{item['name']} {num(item['cost'])}{stack}: {effect}"


def _landmark(landmark: dict[str, Any], aliases: dict[str, list[str]]) -> str:
    x, y = landmark["pos"]
    also = "".join(f', or "{alias}"' for alias in aliases.get(landmark["name"], []))
    return f"{landmark['name']} ({round(x)}, {round(y)}){also}"


def system_prompt(
    seat: int, catalog: Catalog, *, decision_interval: float, chat_enabled: bool
) -> str:
    """The rules, `seat`'s team, role, champion and full kit, the other champions in
    brief, the items, seats, and landmarks, the chat rules (or that chat is off), and
    `ACTION_FORMAT`."""
    me = catalog.seat(seat)
    mine = catalog.champion(me["champion"])
    summoners = {s["name"]: s["text"] for s in catalog.raw["summoners"]}
    aliases: dict[str, list[str]] = {}
    for alias, name in catalog.raw["landmark_aliases"].items():
        aliases.setdefault(name, []).append(alias)
    if chat_enabled:
        chat = (
            f"Team chat: one message a decision, up to {MAX_CHAT_CHARS} characters, read by"
            " your four teammates at their next decision and never by the enemy. Teammates do"
            " not see your standing order or notes: chat and pings are how plans are shared."
        )
    else:
        chat = "Team chat is off for this match: a chat you write is dropped."
    size = num(catalog.raw["map_size"])
    lines = [
        f"You are seat {seat} in a 5v5 MOBA: {me['team']} {me['role']}, playing {me['champion']}.",
        (
            f"The game pauses while all ten seats decide at once, every {num(decision_interval)}"
            " game seconds; in between, your champion carries out its standing order."
        ),
        _seats(catalog),
        "Rules:",
        *(rule.format(size=size, near=num(NEAR_STRUCTURE)) for rule in _RULES),
        f"Your champion: {_champion_header(mine)}. Numbers by rank:",
        *(ability["text"] for ability in mine["abilities"]),
        summoners["flash"],
        summoners[mine["summoner"]],
        "The other champions, which both teams field (cooldown and mana left out):",
    ]
    for champion in catalog.raw["champions"]:
        if champion["name"] != mine["name"]:
            lines.append(f"{_champion_header(champion)}:")
            lines += [_COST.sub("", ability["text"]) for ability in champion["abilities"]]
    lines += [
        "Items (six slots; Boots at most one pair), with cost and what each gives:",
        *(_item(item) for item in catalog.raw["items"]),
        "Landmarks (a name works wherever a point does; camp names end in camp):",
        *(_landmark(lm, aliases) for lm in catalog.raw["landmarks"]),
        chat,
        ACTION_FORMAT,
    ]
    return "\n".join(lines)


@dataclass
class HistoryEntry:
    """One of a seat's past decisions: when it was made, what was read of it (the parsed
    decision as compact JSON, or the failure), and what came of it."""

    game_secs: float
    decision: str
    results: list[str]


@dataclass
class TurnInput:
    """What one decision's user message is made of: the seat's observation, its notes,
    its recent decisions, what happened to its previous decision (each element accepted
    or rejected with its reason, parse errors, or a timeout), and the team chat, as
    (seat, message), received since then."""

    obs: dict[str, Any]
    notes: str | None
    history: list[HistoryEntry]
    results: list[str]
    chat: list[tuple[int, str]]


def user_message(turn: TurnInput, catalog: Catalog) -> str:
    """The seat's notes, its history oldest first, the previous decision's results, the
    chat received, then the observation; a part with nothing in it leaves no line."""
    lines = []
    if turn.notes:
        lines.append(f"your notes: {turn.notes}")
    if turn.history:
        lines.append("your recent decisions, oldest first:")
        for entry in turn.history:
            results = f" -> {'; '.join(entry.results)}" if entry.results else ""
            lines.append(f"{clock(entry.game_secs)} {entry.decision}{results}")
    if turn.results:
        lines.append("results of your last decision: " + "; ".join(turn.results))
    if turn.chat:
        lines.append("team chat since your last decision:")
        lines += [
            f"{champion_tag(seat, catalog)}: {json.dumps(message, ensure_ascii=False)}"
            for seat, message in turn.chat
        ]
    lines.append(render_observation(turn.obs, catalog))
    return "\n".join(lines)
