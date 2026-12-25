"""What each seat's model reads: the system prompt, and the user message of each turn.

Every seat gets the same scaffold: nothing here takes or depends on which model fills a
seat, and two seats of one role differ only in the words naming their team and in the
decision examples, each team's written for its own side of the map (Red's are Blue's
mirrored), so a mirror match favours neither side.
"""

import json
import re
from dataclasses import dataclass
from typing import Any

from moba_env.catalog import Catalog
from moba_env.llm.actions import MAX_CHAT_CHARS, action_format
from moba_env.llm.render import (
    NEAR_STRUCTURE,
    TEAMS,
    champion_tag,
    clock,
    mods_text,
    num,
    pct,
    render_observation,
)


def _more_or_less(fraction: float) -> str:
    """A signed fraction as a change: `0.5` reads `50% more`, `-0.4` reads `40% less`."""
    return f"{pct(abs(fraction))} {'more' if fraction >= 0 else 'less'}"


def _secs(secs: float) -> str:
    """Seconds, as in `1.5 s`."""
    return f"{num(secs)} s"


def _ordinal(n: int) -> str:
    """`3rd`, `2nd`, `11th`."""
    suffix = "th" if n % 100 in (11, 12, 13) else {1: "st", 2: "nd", 3: "rd"}.get(n % 10, "th")
    return f"{n}{suffix}"


def _listed(words: list[str]) -> str:
    """`Q`, `Q and W`, `Q, W, and E`."""
    if len(words) < 3:
        return " and ".join(words)
    return ", ".join(words[:-1]) + f", and {words[-1]}"


def _ranks(rank_levels: list[list[int]]) -> str:
    """The level each rank needs, slots that need alike named together."""
    slots: dict[tuple[int, ...], list[str]] = {}
    for slot, levels in zip("QWER", rank_levels, strict=True):
        slots.setdefault(tuple(levels), []).append(slot)
    return ", ".join(
        f"{_listed(names)} ranks {'/'.join(str(r + 1) for r in range(len(levels)))} need"
        f" levels {'/'.join(map(str, levels))}"
        for levels, names in slots.items()
    )


def _rules(catalog: Catalog) -> list[str]:
    """The rules of the game, every number in them read from the catalog."""
    r = catalog.raw["rules"]
    combat, levels, st, mi, ec = (
        r[k] for k in ("combat", "levels", "structures", "minions", "economy")
    )
    shop, vi, ju, co = (r[k] for k in ("shop", "vision", "jungle", "controller"))
    size = num(catalog.raw["map_size"])
    gold = ", ".join(f"{kind} {num(g)}" for kind, g in ec["minion_gold"].items())
    tower, core_tower = num(st["tower_range"]), num(st["core_tower_range"])
    reach = (
        f"Towers shoot enemies within {tower}"
        if tower == core_tower
        else f"Lane towers shoot enemies within {tower}, core towers within {core_tower}"
    )
    resist, haste = num(combat["resist_scale"]), num(combat["haste_scale"])
    return [
        (
            f"Map: {size} by {size}, x to the right and y up. Blue's base is bottom-left, red's"
            " top-right. Top lane runs up the left edge and along the top edge, mid lane along"
            " the diagonal between the bases, bot lane along the bottom edge and up the right"
            " edge. The river crosses from top-left to bottom-right through the map center, the"
            " titan pit on its top-left stretch and the ember pit on its bottom-right one. Each"
            " team's jungle lies between its lanes and the river, split by mid lane."
        ),
        (
            "Structures: in each lane each team has an outer, an inner, and a base tower, then"
            " a barracks; behind them stand its core towers and its core. A structure takes"
            " damage only while vulnerable: a tower once the one before it in its lane is"
            " down, a barracks once its lane's base tower is down, the core towers while any"
            " barracks of their team is down, the core once its core towers are all down."
            " Destroy the enemy core to win. A destroyed barracks comes back"
            f" {clock(st['barracks_respawn_secs'])} later; while it is down, the other team's"
            " waves in its lane each bring a super minion. At the time cap,"
            f" {clock(catalog.raw['max_game_secs'])}, more structures destroyed wins, then more"
            " gold earned."
        ),
        (
            f"{reach}: first an enemy champion in range that hit a champion of the tower's team"
            f" in range in the last {_secs(st['tower_aggro_secs'])}, else the tower's current"
            " target, else the nearest enemy minion, else the nearest enemy champion. Each"
            f" further shot in a row at a champion deals {pct(st['tower_ramp_step'])} more, up"
            f" to +{pct(st['tower_ramp_step'] * st['tower_ramp_max'])}."
        ),
        (
            f"Your fountain restores {pct(st['fountain_regen_frac'])} of max HP and mana per"
            f" second within {num(st['fountain_radius'])} of it; the enemy fountain deals"
            f" {num(st['fountain_dps'])} true damage per second there. You buy and sell only in"
            f" your fountain or while dead; selling refunds {pct(shop['sell_refund_frac'])}."
            " Buying an upgrade consumes owned components at full credit, including parts of missing components."
            f" You have {shop['item_slots']} item slots, and Boots can't be bought while you"
            f" own Boots. A Health Potion restores {num(shop['potion_heal'])} HP over"
            f" {_secs(shop['potion_secs'])}."
        ),
        (
            f"Minions: every {_secs(mi['wave_interval_secs'])} from"
            f" {clock(mi['first_wave_secs'])} a wave leaves each base in every lane:"
            f" {mi['melee_per_wave']} melee and {mi['casters_per_wave']} casters, and a siege"
            f" minion every {_ordinal(mi['siege_early_every'])} wave (every"
            f" {_ordinal(mi['siege_late_every'])} from {clock(mi['siege_late_start_secs'])})."
            " They walk their lane and attack enemies near them, first an enemy champion that"
            " hit a champion of their team nearby in the last"
            f" {_secs(mi['aggro_window_secs'])}."
        ),
        (
            f"Gold: {num(ec['starting_gold'])} at the start, {num(ec['passive_gold_per_sec'])}"
            f" per second from {clock(ec['passive_gold_start_secs'])}, the last hit on an enemy"
            f" minion ({gold}), {num(ec['kill_gold'])} for a champion kill and"
            f" {num(ec['assist_pool'])} split among its assists, and"
            f" {num(ec['tower_gold_each'])} for a tower and {num(ec['barracks_gold_each'])} for"
            " a barracks to every member of the team. Experience comes from enemy minions dying"
            f" within {num(ec['xp_share_radius'])} of you ({pct(ec['xp_share_factor'])} each"
            " when champions share it) and from kills."
        ),
        (
            f"Levels: each level up to {levels['max_level']} gives a skill point. A rank needs a"
            f" level: {_ranks(levels['rank_levels'])}."
        ),
        (
            "Death: a champion respawns in its fountain after"
            f" {num(ec['respawn_base_secs'])} + {num(ec['respawn_per_level_secs'])} x level"
            f" seconds, {pct(ec['respawn_late_per_min'])} longer per minute after"
            f" {clock(ec['respawn_late_start_mins'] * 60)}, with its standing order reset to"
            " hold. While dead you can only buy, sell, level up, and ping."
        ),
        (
            f"Recall: {_secs(co['recall_secs'])} of standing still"
            f" ({_secs(co['recall_secs'] * ju['titan_recall_factor'])} with the titan"
            " blessing), then you are in your fountain. Damage, a cast or summoner spell, or"
            " any new standing order but hold cancels it, so while recalling leave"
            " standing_order out or send hold."
        ),
        (
            f"Vision: you see what your team sees. Champions see {num(vi['champion_sight'])},"
            f" minions {num(vi['minion_sight'])}, towers {num(vi['tower_sight'])}, stealth"
            f" wards {num(vi['stealth_ward_sight'])}, sentry wards"
            f" {num(vi['sentry_ward_sight'])}; walls block sight and monsters give none. A unit"
            " in a bush is seen only from inside that bush; a champion in a bush that hits an"
            f" enemy champion is revealed for {_secs(vi['reveal_secs'])}."
        ),
        (
            f"Wards are placed within {num(vi['ward_place_range'])} of you and die to"
            f" {num(vi['ward_hp'])} basic attacks. Stealth wards come from your trinket:"
            f" {vi['ward_charges']} charges, a charge back every"
            f" {_secs(vi['ward_recharge_secs'])}; each lasts {_secs(vi['stealth_ward_secs'])},"
            f" you keep at most {vi['max_stealth_wards']} (another removes the oldest), and the"
            f" enemy sees them only within {num(vi['sentry_ward_sight'])} of its sentry wards."
            " Sentry wards are bought: the enemy sees them, they last until killed, you keep at"
            f" most {vi['max_sentry_wards']} (another removes the oldest), and they reveal enemy"
            f" stealth wards within {num(vi['sentry_ward_sight'])}."
        ),
        (
            f"Jungle camps spawn at {clock(ju['camp_first_spawn_secs'])}; a small camp respawns"
            f" {clock(ju['small_camp_respawn_secs'])} after it is cleared, a buff camp"
            f" {clock(ju['buff_camp_respawn_secs'])}. The haste camp's killer gets"
            f" +{num(ju['haste_ability_haste'])} ability haste and"
            f" +{pct(ju['haste_mana_regen_pct'])} mana regen for {_secs(ju['camp_buff_secs'])};"
            f" the fury camp's killer gets, for {_secs(ju['camp_buff_secs'])}, basic attacks"
            f" that burn for {num(ju['fury_burn_dps'])} true damage per second and slow by"
            f" {pct(ju['fury_slow'])}, each for {_secs(ju['fury_effect_secs'])}. Each monster"
            " pays its killer gold and experience. Monsters fight back, and go home fully"
            f" healed when drawn {num(ju['leash_range'])} from their camp."
        ),
        (
            f"Ember (ember pit) spawns at {clock(ju['ember_first_spawn_secs'])} and"
            f" {clock(ju['ember_respawn_secs'])} after each death; each kill gives the killing"
            f" team a lasting +{pct(ju['ember_damage_per_stack'])} damage dealt, up to"
            f" {ju['ember_max_stacks']} stacks, and {num(ju['ember_gold'])} gold and"
            f" {num(ju['ember_xp'])} experience to each member."
            f" Titan (titan pit) spawns at {clock(ju['titan_first_spawn_secs'])} and"
            f" {clock(ju['titan_respawn_secs'])} after each death; its kill gives each member"
            f" {num(ju['titan_gold'])} gold and {num(ju['titan_xp'])} experience, and each living"
            f" member the titan blessing for"
            f" {_secs(ju['titan_blessing_secs'])}: +{num(ju['titan_ad'])} ad,"
            f" +{num(ju['titan_ap'])} ap, and allied minions within"
            f" {num(ju['titan_aura_range'])} deal"
            f" {_more_or_less(ju['titan_minion_damage_dealt_pct'])} damage and take"
            f" {_more_or_less(ju['titan_minion_damage_taken_pct'])}. Ember and Titan are"
            " strong enough to need several champions."
        ),
        (
            "Damage: armor reduces physical damage and mr magic damage, by the factor"
            f" {resist} / ({resist} + resist); true damage is not reduced. Ability haste"
            f" multiplies cooldowns by {haste} / ({haste} + haste). Cooldowns in the kit text"
            " are before ability haste; summoner spells (Flash, Smite, Heal) ignore haste."
        ),
        (
            "Range: an ability or Flash aimed at a point beyond its range is pulled back to its"
            " range in that direction (then into the map) and still cast; a ward point beyond its"
            " placement range, and an ability or Smite aimed at a unit beyond its range, are"
            " refused (out_of_range). Range to a unit counts from edge to edge, so it reaches a"
            " little past the center distance d you are shown. Ward placement, the fountain, and"
            " shared experience count from your center."
        ),
        (
            "Orders: hold stays and attacks enemies in attack range. farm waits in the lane"
            " a little behind your front minion (your outermost tower if none walk it), last-hits"
            " enemy minions without passing your minions, and keeps out of tower"
            " shots while no allied minion takes them; it never backs off from enemy"
            " champions. push does the same, and between last hits attacks enemy minions too,"
            " then vulnerable enemy structures once no enemy minion is in reach, a tower only"
            " while your minions take its shots. clear_camp fights a camp's monsters until"
            " your team sees the camp empty; it walks to a camp out of sight whether it is up"
            " or not. take_objective heads for the ember or titan pit and fights the objective"
            " once your team sees it; if you have Smite, it smites the objective when Smite is"
            " ready and would kill it. attack_unit chases a visible enemy until it dies or is"
            " out of sight"
            f" {_secs(vi['lose_target_secs'])}, casting its listed abilities as they come up."
            f" attack_move moves, fighting enemies within {num(co['attack_move_radius'])} on the"
            " way. follow stays near an ally and attacks what it attacks. retreat goes to the"
            " nearest allied tower nearer your fountain, then to the fountain."
        ),
        (
            "A refused order or action changes nothing (your standing order stays) and its"
            " reason is reported next turn."
        ),
        (
            "The observation: positions are (x, y) with the nearest landmark, d is the distance"
            f" from you (for structures, shown within {num(NEAR_STRUCTURE)}), units are #id,"
            " times are game time. Minions and monsters come in groups by place, each with one"
            " position and distance."
        ),
    ]


# Consumables give no stats; how each is used.
_CONSUMABLES = {
    "health_potion": "drunk with use_potion",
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
    parts = " + ".join(key.replace("_", " ").title() for key in item["components"])
    recipe = f" (from {parts})" if parts else ""
    return f"{item['name']} {num(item['cost'])}{stack}{recipe}: {effect}"


def _landmark(landmark: dict[str, Any], aliases: dict[str, list[str]]) -> str:
    x, y = landmark["pos"]
    also = "".join(f', or "{alias}"' for alias in aliases.get(landmark["name"], []))
    return f"{landmark['name']} ({round(x)}, {round(y)}){also}"


def system_prompt(
    seat: int, catalog: Catalog, *, decision_interval: float, chat_readers: int
) -> str:
    """The rules, `seat`'s team, role, champion and full kit, the other champions in
    brief, the items, seats, and landmarks, the chat rules for the `chat_readers`
    teammates who read the seat's chat (or, when none do, that chat is off), and the
    decision format as the seat's team reads it (`action_format`)."""
    me = catalog.seat(seat)
    mine = catalog.champion(me["champion"])
    summoners = {s["name"]: s["text"] for s in catalog.raw["summoners"]}
    aliases: dict[str, list[str]] = {}
    for alias, name in catalog.raw["landmark_aliases"].items():
        aliases.setdefault(name, []).append(alias)
    seats = catalog.raw["seats"]
    per_team = sum(s["team"] == me["team"] for s in seats)
    if chat_readers:
        mates = f"your {per_team - 1} teammates"
        readers = mates if chat_readers == per_team - 1 else f"{chat_readers} of {mates}"
        chat = (
            f"Team chat: a message of up to {MAX_CHAT_CHARS} characters with each decision,"
            f" read by {readers} at their next decision and never by the enemy. Teammates do"
            " not see your standing order or notes: chat and pings are how plans are shared."
        )
    else:
        chat = (
            "Team chat is off for this match: a chat you write is dropped. Teammates do not"
            " see your standing order or notes: pings are how plans are shared."
        )
    lines = [
        (
            f"You are seat {seat} in a {per_team}v{per_team} MOBA: {me['team']} {me['role']},"
            f" playing {me['champion']}."
        ),
        (
            f"The game pauses while all {len(seats)} seats decide at once, every"
            f" {num(decision_interval)} game seconds; in between, your champion carries out its"
            " standing order."
        ),
        _seats(catalog),
        "Rules:",
        *_rules(catalog),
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
        "Items, with cost and what each gives:",
        *(_item(item) for item in catalog.raw["items"]),
        "Landmarks (a name works wherever a point does; camp names end in camp):",
        *(_landmark(lm, aliases) for lm in catalog.raw["landmarks"]),
        chat,
        action_format(me["team"], catalog),
    ]
    return "\n".join(lines)


@dataclass
class HistoryEntry:
    """One of a seat's past decisions: when it was made, what was read of it (the parsed
    decision as compact JSON, or why nothing was: an invalid reply or no reply), and what
    came of it (each order and action accepted or rejected with its reason, and each part
    that could not be read)."""

    game_secs: float
    decision: str
    results: list[str]


@dataclass
class TurnInput:
    """What one decision's user message is made of: the seat's observation, its notes,
    its last few decisions oldest first, the newest being the previous decision, each
    with what came of it, and the team chat, as (seat, message), received since then.
    `dropped_since` is the game time of the seat's last reply when the chat or the
    observation's announcements and pings leave out older ones received since then."""

    obs: dict[str, Any]
    notes: str | None
    history: list[HistoryEntry]
    chat: list[tuple[int, str]]
    dropped_since: float | None = None


def user_message(turn: TurnInput, catalog: Catalog) -> str:
    """The seat's notes, its history oldest first, each decision on one line with its
    results, what was dropped, the chat received, then the observation; a part with
    nothing in it leaves no line."""
    lines = []
    if turn.notes:
        lines.append(f"your notes: {turn.notes}")
    if turn.history:
        lines.append("your recent decisions and results, oldest first:")
        for entry in turn.history:
            results = f" -> {'; '.join(entry.results)}" if entry.results else ""
            lines.append(f"{clock(entry.game_secs)} {entry.decision}{results}")
    if turn.dropped_since is not None:
        lines.append(f"older chat and events since {clock(turn.dropped_since)} were dropped")
    if turn.chat:
        lines.append("team chat since your last decision:")
        lines += [
            f"{champion_tag(seat, catalog)}: {json.dumps(message, ensure_ascii=False)}"
            for seat, message in turn.chat
        ]
    lines.append(render_observation(turn.obs, catalog))
    return "\n".join(lines)
