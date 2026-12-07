"""The observation as compact text: what a model reads of the game each turn.

`render_observation` reads only the seat's observation and the catalog, so nothing its
team does not see reaches the text. Numbers are rounded as a decision reads them: HP up
(a living unit shows at least 1), mana and gold down (what can be spent), timers and the
xp still needed up (ready means ready now), positions and distances to the nearest unit.
"""

import math
from typing import Any

from moba_env.catalog import Catalog

TEAMS = ("blue", "red")
_LANES = ("top", "mid", "bot")
# Units of one group this close to the group's first unit share its position and distance.
_CLUSTER_RADIUS = 250.0
# Structures this close show their distance: about one decision's walk, beyond tower range.
NEAR_STRUCTURE = 2500.0


def clock(secs: float) -> str:
    """Game time as m:ss, to the nearest second: `90.0` reads `1:30`."""
    whole = int(secs + 0.5)
    return f"{whole // 60}:{whole % 60:02d}"


def num(x: float) -> str:
    """`x` to at most three decimals, without trailing zeros: `0.65`, `74.4`, `64`."""
    return f"{x:.3f}".rstrip("0").rstrip(".")


def _signed(x: float) -> str:
    return ("+" if x >= 0 else "") + num(x)


def _ready(secs: float) -> str:
    return "ready" if secs <= 0 else f"in {math.ceil(secs)}s"


def mods_text(mods: dict[str, Any]) -> str:
    """A stat modifier's nonzero parts: `+12 ad, +15% attack speed`."""
    parts = [f"{_signed(v)} {key.replace('_', ' ')}" for key, v in mods["flat"].items() if v]
    for key, v in mods.items():
        if key != "flat" and v:
            parts.append(f"{_signed(v * 100)}% {key.removesuffix('_pct').replace('_', ' ')}")
    return ", ".join(parts)


def champion_tag(seat: int, catalog: Catalog) -> str:
    """`seat 0 blue top gravel`: how every line names a champion."""
    s = catalog.seat(seat)
    return f"seat {seat} {s['team']} {s['role']} {s['champion']}"


def structure_name(kind: dict[str, Any]) -> str:
    """`top outer tower`, `core tower 1`, `mid barracks`, `core`: with the team's name
    before it, the structure's landmark name."""
    match kind["type"]:
        case "tower":
            return f"{kind['lane']} {kind['tier']} tower"
        case "core_tower":
            return f"core tower {kind['index']}"
        case "barracks":
            return f"{kind['lane']} barracks"
        case other:
            return str(other).replace("_", " ")


def _hp(hp: float, max_hp: float) -> str:
    return f"hp {math.ceil(hp)}/{math.ceil(max_hp)}"


def pct(fraction: float) -> str:
    """A fraction as a percentage: `0.4` reads `40%`."""
    return f"{num(fraction * 100)}%"


def _status(status: dict[str, Any]) -> str:
    kind = status["kind"]
    match kind["type"]:
        case "slow":
            what = f"slowed {pct(kind['amount'])}"
        case "root":
            what = "rooted"
        case "stun":
            what = "stunned"
        case "shield":
            what = f"shield {math.ceil(kind['amount'])}"
        case "mods":
            what = mods_text(kind["mods"])
        case "burn":
            what = f"burning {num(kind['dps'])}/s"
        case "revealed":
            what = "revealed"
        case "heal_over_time":
            what = f"healing {num(kind['per_sec'])}/s"
        case "haste_buff":
            what = f"haste buff ({mods_text(kind['mods'])})"
        case "fury_buff":
            what = (
                f"fury buff (attacks burn {num(kind['burn_dps'])}/s for {num(kind['secs'])}s"
                f" and slow {pct(kind['slow'])})"
            )
        case "titan_blessing":
            what = f"titan blessing ({mods_text(kind['mods'])})"
        case "empowered_attack":
            what = (
                f"next attack +{math.floor(kind['bonus'])} damage and slows"
                f" {pct(kind['slow'])} for {num(kind['slow_secs'])}s"
            )
        case other:
            what = str(other).replace("_", " ")
    return f"{what} for {math.ceil(status['secs_left'])}s"


class _Text:
    """The lookups every line uses: names from the catalog, and distances from the
    seat's champion."""

    def __init__(self, catalog: Catalog, origin: list[float]) -> None:
        self.catalog = catalog
        self.origin = origin
        self.item_names = {item["id"]: item["name"] for item in catalog.raw["items"]}
        self.landmarks = [(lm["name"], lm["pos"]) for lm in catalog.raw["landmarks"]]
        self.ticks_per_sec = catalog.raw["ticks_per_sec"]

    def at(self, pos: list[float], landmark: str | None = None) -> str:
        """`(x, y) landmark`, the landmark the nearest one unless given."""
        if landmark is None:
            landmark = min(self.landmarks, key=lambda lm: math.dist(lm[1], pos))[0]
        return f"({round(pos[0])}, {round(pos[1])}) {landmark}"

    def d(self, pos: list[float]) -> str:
        return f"d {round(math.dist(self.origin, pos))}"

    def items(self, slots: list[dict[str, Any] | None]) -> str:
        held = [
            self.item_names[s["item"]] + (f" x{s['count']}" if s["count"] > 1 else "")
            for s in slots
            if s is not None
        ]
        return ", ".join(held) or "none"

    def tag(self, seat: int) -> str:
        return champion_tag(seat, self.catalog)

    def when(self, tick: int) -> str:
        return clock(tick / self.ticks_per_sec)

    def order(self, order: dict[str, Any]) -> str:
        """A standing order as its type and what it is aimed at."""
        kind = order["type"]
        match kind:
            case "move_to" | "attack_move":
                return f"{kind} {self.at(order['point'])}"
            case "attack_unit":
                cast = f" casting {', '.join(order['cast'])}" if order["cast"] else ""
                return f"{kind} #{order['target']}{cast}"
            case "farm" | "push":
                return f"{kind} {order['lane']}"
            case "clear_camp":
                return f"{kind} {order['camp']}"
            case "take_objective":
                return f"{kind} {order['objective']}"
            case "follow":
                return f"{kind} {self.tag(order['ally'])}"
            case _:
                return str(kind)

    def event(self, event: dict[str, Any]) -> str:
        match event["type"]:
            case "champion_killed":
                victim = self.tag(event["victim"])
                if event["killer"] is None:
                    text = f"{victim} died"
                else:
                    text = f"{self.tag(event['killer'])} killed {victim}"
                if event["assists"]:
                    text += ", assists " + ", ".join(self.tag(a) for a in event["assists"])
                return text
            case "structure_destroyed":
                by = "" if event["by"] is None else f" by {self.tag(event['by'])}"
                return f"{event['team']} {structure_name(event['kind'])} destroyed{by}"
            case "objective_spawned":
                return f"{event['objective']} spawned"
            case "objective_killed":
                who = event["team"] if event["by"] is None else self.tag(event["by"])
                return f"{who} killed {event['objective']}"
            case "barracks_respawned":
                return f"{event['team']} {event['lane']} barracks respawned"
            case "game_over":
                outcome = event["outcome"]
                winner = f"{outcome['winner']} wins" if outcome["winner"] else "draw"
                return f"game over, {winner} ({outcome['reason'].replace('_', ' ')})"
            case other:
                return str(other).replace("_", " ")


def _clusters(t: _Text, units: list[dict[str, Any]]) -> list[tuple[list[float], list[Any]]]:
    """`units` grouped by place, nearest group first: each unit joins the first group
    whose first unit is within the cluster radius."""
    groups: list[tuple[list[float], list[Any]]] = []
    for unit in units:
        for anchor, members in groups:
            if math.dist(anchor, unit["pos"]) <= _CLUSTER_RADIUS:
                members.append(unit)
                break
        else:
            groups.append((unit["pos"], [unit]))
    return sorted(groups, key=lambda group: math.dist(t.origin, group[0]))


def _unit_groups(t: _Text, units: list[dict[str, Any]], name: str) -> list[str]:
    """Each group of `units` as `(x, y) landmark d N: #id <name> hp a/b, ...`."""
    return [
        f"{t.at(anchor)} {t.d(anchor)}: "
        + ", ".join(
            f"#{u['id']} {str(u['kind'][name]).replace('_', ' ')} {_hp(u['hp'], u['max_hp'])}"
            for u in members
        )
        for anchor, members in _clusters(t, units)
    ]


def render_observation(obs: dict[str, Any], catalog: Catalog) -> str:
    """`obs` (`Engine.observe`) as the compact text a model reads, one fact group a line."""
    t = _Text(catalog, obs["me"]["pos"])
    lines = [*_news(t, obs), *_me(t, obs), *_champions(t, obs), *_units(t, obs)]
    return "\n".join([*lines, *_structures(t, obs)])


def _sides(obs: dict[str, Any]) -> list[str]:
    """The teams, the seat's own first."""
    return sorted(TEAMS, key=lambda name: name != obs["team"])


def _count(n: int, noun: str) -> str:
    """`n` of `noun`: `1 kill`, `3 kills`."""
    return f"{n} {noun}" if n == 1 else f"{n} {noun}s"


def _news(t: _Text, obs: dict[str, Any]) -> list[str]:
    """Time and score, the epic objectives, and the announcements and pings."""
    secs = obs["game_secs"]
    score = "; ".join(
        f"{name}: {_count(s['kills'], 'kill')},"
        f" {_count(s['structures_destroyed'], 'structure')} destroyed,"
        f" {_count(s['ember_stacks'], 'ember stack')}"
        for name, s in zip(TEAMS, obs["score"]["teams"], strict=True)
    )
    objectives = []
    for o in obs["objectives"]:
        if o["alive"]:
            objectives.append(f"{o['objective']} up")
        elif o["respawn_secs"] is not None:
            objectives.append(f"{o['objective']} spawns {clock(secs + o['respawn_secs'])}")
        else:
            objectives.append(f"{o['objective']} down")
    if (blessing := obs["score"]["titan_blessing_secs"]) is not None:
        objectives.append(f"{obs['team']} titan blessing for {math.ceil(blessing)}s")
    lines = [f"time {clock(secs)}; score {score}", "objectives: " + ", ".join(objectives)]
    if obs["announcements"]:
        lines.append("events:")
        lines += [f"{t.when(a['tick'])} {t.event(a['event'])}" for a in obs["announcements"]]
    if obs["pings"]:
        lines.append("pings:")
        lines += [
            f"{t.when(p['tick'])} {t.tag(p['seat'])} pinged {p['kind'].replace('_', ' ')}"
            f" at {t.at(p['pos'])}"
            for p in obs["pings"]
        ]
    return lines


def _me(t: _Text, obs: dict[str, Any]) -> list[str]:
    """The seat's own champion in full."""
    me = obs["me"]
    stats = me["stats"]
    state = []
    if me["respawn_secs"] is not None:
        state.append(f"dead, back in {math.ceil(me['respawn_secs'])}s")
    else:
        state += [
            t.at(me["pos"], me["nearest_landmark"]),
            _hp(me["hp"], stats["max_hp"]),
            f"mana {math.floor(me['mana'])}/{math.floor(stats['max_mana'])}",
        ]
    if me["recall_secs_left"] is not None:
        state.append(f"recalling, home in {math.ceil(me['recall_secs_left'])}s")
    levels = t.catalog.raw["rules"]["levels"]
    level = me["level"]
    if level < levels["max_level"]:
        needed = math.ceil(levels["xp_to_next"][level - 1] - me["xp"])
        state += [f"level {level}", f"{needed} xp to level {level + 1}"]
    else:
        state += [f"level {level}", "max level"]
    if me["skill_points"]:
        state.append(f"skill points {me['skill_points']}")
    state += [f"gold {math.floor(me['gold'])}", f"ward charges {me['ward_charges']}"]
    abilities = [
        f"{slot} rank {rank} {_ready(cd)}" if rank else f"{slot} not learned"
        for slot, rank, cd in zip("QWER", me["ranks"], me["cooldowns_secs"], strict=True)
    ]
    spell = t.catalog.champion(me["champion"])["summoner"]
    # Max HP and mana are on the first line.
    shown = [
        f"{key.replace('_', ' ')} {num(v)}"
        for key, v in stats.items()
        if key not in ("max_hp", "max_mana")
    ]
    lines = [
        f"you: {t.tag(obs['seat'])} #{me['id']} " + ", ".join(state),
        (
            f"abilities: {', '.join(abilities)}; flash {_ready(me['flash_cd_secs'])},"
            f" {spell} {_ready(me['spell_cd_secs'])}"
        ),
        "stats: " + ", ".join(shown),
        f"items: {t.items(me['items'])}",
        f"order: {t.order(me['order'])}",
    ]
    if me["statuses"]:
        lines.append("statuses: " + ", ".join(_status(s) for s in me["statuses"]))
    return lines


def _champions(t: _Text, obs: dict[str, Any]) -> list[str]:
    """The allies, the enemies the team sees, and the enemies it does not."""
    lines = ["allies:"]
    for ally in obs["allies"]:
        spell = t.catalog.champion(ally["champion"])["summoner"]
        r = "R not learned" if ally["r_cd_secs"] is None else f"R {_ready(ally['r_cd_secs'])}"
        if ally["respawn_secs"] is not None:
            where = f"dead, back in {math.ceil(ally['respawn_secs'])}s"
        else:
            where = (
                f"{t.at(ally['pos'], ally['nearest_landmark'])} {t.d(ally['pos'])},"
                f" {_hp(ally['hp'], ally['max_hp'])}, mana {math.floor(ally['mana'])}"
            )
        lines.append(
            f"{t.tag(ally['seat'])} #{ally['id']} {where}, level {ally['level']}, {r},"
            f" flash {_ready(ally['flash_cd_secs'])}, {spell} {_ready(ally['spell_cd_secs'])},"
            f" items {t.items(ally['items'])}"
        )
    lines.append("enemies:")
    for enemy in obs["enemies"]:
        statuses = "".join(f", {_status(s)}" for s in enemy["statuses"])
        lines.append(
            f"{t.tag(enemy['seat'])} #{enemy['id']}"
            f" {t.at(enemy['pos'], enemy['nearest_landmark'])} {t.d(enemy['pos'])},"
            f" {_hp(enemy['hp'], enemy['max_hp'])}, mana {math.floor(enemy['mana'])},"
            f" level {enemy['level']}, items {t.items(enemy['items'])}{statuses}"
        )
    seen = {enemy["seat"] for enemy in obs["enemies"]}
    hidden = [
        t.tag(s["seat"])
        for s in t.catalog.raw["seats"]
        if s["team"] != obs["team"] and s["seat"] not in seen
    ]
    if hidden:
        lines.append("not in sight: " + ", ".join(hidden))
    return lines


def _units(t: _Text, obs: dict[str, Any]) -> list[str]:
    """Minions by lane and team, monsters by camp, and wards by team."""
    units = obs["units"]
    minions = [u for u in units if u["kind"]["type"] == "minion"]
    minion_lines = []
    for lane in _LANES:
        for side in _sides(obs):
            group = [u for u in minions if u["team"] == side and u["kind"]["lane"] == lane]
            if group:
                minion_lines.append(
                    f"{side} {lane}: " + "; ".join(_unit_groups(t, group, "minion"))
                )
    lines = ["minions:", *minion_lines] if minion_lines else []
    monsters = [u for u in units if u["kind"]["type"] == "monster"]
    if monsters:
        lines += ["monsters:", *_unit_groups(t, monsters, "monster")]
    ward_lines = []
    for side in _sides(obs):
        wards = [u for u in units if u["kind"]["type"] == "ward" and u["team"] == side]
        listed = [
            f"{w['kind']['ward']} {t.at(w['pos'])} {t.d(w['pos'])}"
            if side == obs["team"]
            else f"#{w['id']} {w['kind']['ward']} {_hp(w['hp'], w['max_hp'])}"
            f" {t.at(w['pos'])} {t.d(w['pos'])}"
            for w in wards
        ]
        if listed:
            ward_lines.append(f"{side}: " + ", ".join(listed))
    if ward_lines:
        lines += ["wards:", *ward_lines]
    return lines


def _structures(t: _Text, obs: dict[str, Any]) -> list[str]:
    """Each team's standing structures, and its destroyed barracks until they return."""
    lines = ["structures:"]
    for side in _sides(obs):
        listed = []
        for s in obs["structures"]:
            if s["team"] != side:
                continue
            name = structure_name(s["kind"])
            if s["alive"]:
                ident = "" if side == obs["team"] else f"#{s['id']} "
                vulnerable = " vulnerable" if s["vulnerable"] else ""
                near = math.dist(t.origin, s["pos"]) <= NEAR_STRUCTURE
                d = f" {t.d(s['pos'])}" if near else ""
                listed.append(f"{ident}{name} {_hp(s['hp'], s['max_hp'])}{vulnerable}{d}")
            elif s["respawn_secs"] is not None:
                listed.append(f"{name} down, back {clock(obs['game_secs'] + s['respawn_secs'])}")
        lines.append(f"{side}: " + ", ".join(listed))
    return lines
