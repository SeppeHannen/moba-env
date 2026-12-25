"""Typed player data. Only this boundary reads engine observation dictionaries."""

from dataclasses import dataclass
from functools import cached_property
from typing import Any, Literal, NamedTuple

from moba_env._core import Engine

from .camera import Camera, Point
from .layout import Box, Layout, contains
from .nameplates import bar_center, paint_order

Wire = dict[str, Any]


@dataclass(frozen=True)
class SpellAmount:
    """Raw primary effect per target across all pulses, excluding contact bonuses."""

    kind: Literal["physical", "bonus_physical", "magic", "true_damage", "healing", "shield"]
    base: float
    stat: Literal["attack_damage", "ability_power", "max_health", "levels_gained"]
    stat_value: float
    ratio: float
    total: float
    pulses: int
    missing_health_ratio: float

    @property
    def per_pulse(self) -> float:
        """Return the raw amount for one hit or pulse."""
        return self.total / self.pulses


class SummonerSpell(NamedTuple):
    slot: str
    name: str
    cooldown: float
    amount: SpellAmount | None


@dataclass(frozen=True)
class RankValues:
    """Cost, cooldown in seconds, and raw effects at one rank and fixed caster stats."""

    rank: int
    mana: float
    duration: float
    amount: SpellAmount | None
    bonuses: dict[str, float]


@dataclass(frozen=True)
class AbilityGuide:
    summary: str
    rank_levels: tuple[int, ...]


@dataclass(frozen=True)
class Ability:
    slot: str
    name: str
    targeting: str
    reach: float
    rank: int
    cooldown: float
    mana: float
    description: str
    duration: float
    radius: float
    width: float
    cast_ticks: int
    amount: SpellAmount | None
    bonuses: dict[str, float]
    guide: AbilityGuide
    progression: tuple[RankValues, ...]

    @property
    def next_rank(self) -> RankValues | None:
        """Return the upgrade for a learned ability below its maximum rank."""
        return self.progression[self.rank] if 0 < self.rank < len(self.progression) else None

    @property
    def required_level(self) -> int | None:
        """Return the level to learn or upgrade this ability, or None at maximum rank."""
        levels = self.guide.rank_levels
        return levels[self.rank] if self.rank < len(levels) else None


@dataclass(frozen=True)
class CastBar:
    name: str
    duration: int
    remaining: int

    @property
    def progress(self) -> float:
        """Return the visible preparation fraction before release."""
        return 1 - self.remaining / self.duration


@dataclass(frozen=True)
class Motion:
    heading: Point
    moving: bool
    in_brush: bool
    aim: Point | None
    windup: float
    shield: float
    boosted: bool
    resetting: bool
    recalling: bool
    casting: CastBar | None


@dataclass(frozen=True)
class Cue:
    tick: int
    actor: int
    team: str | None
    origin: Point
    destination: Point | None
    action: str
    amount: float
    body: str
    kind: str
    counterpart: int | None


@dataclass(frozen=True)
class Feedback:
    tick: int
    action: str
    pixel: Point
    destination: Point | None
    target: int | None
    rejection: str | None


@dataclass(frozen=True)
class Equipment:
    identifier: str
    count: int


@dataclass(frozen=True)
class Entity:
    identity: int
    kind: str
    name: str
    team: str | None
    position: Point
    health: float
    maximum: float
    lift: float = 0.0
    vulnerable: bool = True
    statuses: tuple[str, ...] = ()
    winding_up: bool = False
    dashing: bool = False
    seat: int | None = None
    motion: Motion | None = None
    level: int = 0
    equipment: tuple[Equipment | None, ...] = ()
    mana: float = 0.0
    timers: tuple[tuple[str, float], ...] = ()

    @property
    def fraction(self) -> float:
        """Return the bar fill fraction."""
        return self.health / self.maximum

    @property
    def bar_width(self) -> float:
        """Return the health bar width at reference resolution."""
        return 76.0 if self.kind == "champion" else 36.0 if self.kind == "minion" else 56.0

    @property
    def size(self) -> float:
        """Return model and selection scale in ground units."""
        return {
            "champion": 78.0,
            "minion": 43.0,
            "monster": 113.0 if self.name in ("ember", "titan") else 62.0,
            "ward": 32.0,
            "core": 147.0,
        }.get(self.kind, 93.0)


@dataclass(frozen=True)
class Effect:
    kind: str
    team: str
    position: Point
    radius: float
    outline: tuple[Point, ...]
    direction: Point = (0.0, 0.0)
    owner: int | None = None
    target: int | None = None
    starts: int = 0
    ends: int = 0
    spell: str | None = None


@dataclass(frozen=True)
class Item:
    identifier: str
    name: str
    cost: float
    description: str
    components: tuple[str, ...]
    stats: frozenset[str]


@dataclass(frozen=True)
class Footprint:
    reach: float
    radius: float
    width: float
    cast_ticks: int


@dataclass(frozen=True)
class Map:
    size: float
    seats: dict[str, tuple[int, ...]]
    recall_seconds: float
    shapes: dict[str, Footprint]
    guides: dict[str, AbilityGuide]
    lanes: dict[str, tuple[Point, ...]]
    walls: tuple[tuple[Point, ...], ...]
    bushes: tuple[tuple[Point, ...], ...]
    fountains: dict[str, Point]
    items: tuple[Item, ...]
    xp_to_next: tuple[float, ...]
    refund: float
    tower_range: float
    level_orders: dict[str, tuple[str, ...]]
    camps: tuple[Point, ...]
    pits: tuple[Point, ...]
    summoners: dict[str, tuple[str, float]]


@dataclass(frozen=True)
class PersonalScore:
    kills: int
    deaths: int
    assists: int
    minion_kills: int


@dataclass(frozen=True)
class Player:
    seat: int
    team: str
    role: str
    tick: int
    champion: Entity
    entities: tuple[Entity, ...]
    effects: tuple[Effect, ...]
    abilities: tuple[Ability, ...]
    mana: float
    maximum_mana: float
    attack_range: float
    attack_damage: float
    level: int
    skill_points: int
    gold: float
    wards: int
    flash: float
    spell: str
    spell_cooldown: float
    spell_amount: SpellAmount
    recall: float | None
    respawn: float | None
    kills: tuple[int, int]
    recent: tuple[Cue, ...]
    embers: tuple[int, int]
    titan: float | None
    ruins: tuple[Entity, ...]
    outcome: str | None
    prices: dict[str, float]
    can_trade: bool
    attack_speed: float
    ability_power: float
    armor: float
    resistance: float
    move_speed: float
    haste: float
    personal: PersonalScore
    experience: float

    def can_upgrade(self, ability: Ability) -> bool:
        """Show and accept a rank click only when the catalog allows spending a point."""
        required = ability.required_level
        return self.skill_points > 0 and required is not None and self.level >= required

    @property
    def summoners(self) -> tuple[SummonerSpell, SummonerSpell]:
        """Label the two summoner slots for display and vector consumers."""
        return (
            SummonerSpell("D", "flash", self.flash, None),
            SummonerSpell("F", self.spell, self.spell_cooldown, self.spell_amount),
        )

    @property
    def items(self) -> tuple[str | None, ...]:
        """Resolve the six equipment keys in slot order."""
        return tuple(slot.identifier if slot else None for slot in self.champion.equipment)


@dataclass(frozen=True)
class ShopState:
    selected: str | None = None
    filters: frozenset[str] = frozenset()
    recommended: bool = False


@dataclass(frozen=True)
class View:
    player: Player
    camera: Camera
    cursor: Point
    shopping: bool
    following: bool
    held: frozenset[str]
    feedback: str
    last: Feedback | None = None
    preview: str | None = None
    selected: int | None = None
    shop: ShopState = ShopState()

    @property
    def champions_only(self) -> bool:
        """Limit discretionary targeting to champions while the modifier is held."""
        return "`" in self.held

    @property
    def inspected(self) -> Entity | None:
        """Resolve the pinned target only against this seat's current observation."""
        return next(
            (u for u in self.player.entities if u.identity == self.selected and u.health > 0), None
        )

    @cached_property
    def panels(self) -> tuple[Box, ...]:
        """Reserve the current HUD rectangles for labels and pointer checks."""
        return Layout(self.camera.display).panels(self.selected is not None)

    @cached_property
    def bar_units(self) -> tuple[Entity, ...]:
        """Share a stable back-to-front order across painting, picking and labels."""
        return paint_order(self)

    @cached_property
    def _bars(self) -> dict[int, Point]:
        """Project each unit independently of nearby units and interface panels."""
        return {unit.identity: bar_center(self, unit) for unit in self.bar_units}

    def bar_positions(self) -> dict[int, Point]:
        """Return bar centers in pixels, including clipped and covered anchors."""
        return self._bars.copy()

    def scene_pixel(self, point: Point) -> bool:
        """Exclude opaque interface panels when picking or labeling scene anchors."""
        display = self.camera.display
        return (
            display.contains(point)
            and not self.shopping
            and "tab" not in self.held
            and not any(contains(box, point) for box in self.panels)
        )

    def on_screen(self, unit: Entity) -> bool:
        """Test the unit's ground anchor against the playable viewport."""
        return unit.health > 0 and self.scene_pixel(self.camera.project(unit.position))


def item_description(item: Wire) -> str:
    """Describe the actual stat changes, or the control for a consumable."""
    if item["id"] == "health_potion":
        return "H   Restore health over time"
    if item["id"] == "sentry_ward":
        return "Y   Place a sentry to reveal hidden wards"
    return modifier_text(item["mods"])


def modifier_text(mods: Wire) -> str:
    """Describe flat and percentage changes from equipment and timed effects."""
    values = [
        f"{amount:+g} {key.replace('_', ' ')}" for key, amount in mods["flat"].items() if amount
    ]
    values.extend(
        f"{value:+.0%} {key.removesuffix('_pct').replace('_', ' ')}"
        for key, value in mods.items()
        if key != "flat" and value
    )
    return "  ·  ".join(values)


def read_item(row: Wire) -> Item:
    """Derive filters from positive stat modifiers, independent of display text."""
    modifiers = row["mods"]
    stats = {key for key, value in modifiers["flat"].items() if value > 0}
    stats.update(
        key.removesuffix("_pct") for key, value in modifiers.items() if key != "flat" and value > 0
    )
    return Item(
        row["id"],
        row["name"],
        row["cost"],
        item_description(row),
        tuple(row["components"]),
        frozenset(stats),
    )


def read_map(terrain: Wire, catalog: Wire) -> Map:
    """Load constant game data once per match."""
    shapes = {s["name"]: s for s in terrain["shapes"]}
    return Map(
        catalog["map_size"],
        {
            team: tuple(s["seat"] for s in catalog["seats"] if s["team"] == team)
            for team in ("blue", "red")
        },
        catalog["rules"]["controller"]["recall_secs"],
        {
            a["name"]: Footprint(
                a["range"],
                shapes[a["name"]]["radius"],
                shapes[a["name"]]["width"],
                shapes[a["name"]]["cast_ticks"],
            )
            for kit in catalog["champions"]
            for a in kit["abilities"]
        },
        {
            a["name"]: AbilityGuide(shapes[a["name"]]["summary"], tuple(levels))
            for kit in catalog["champions"]
            for a, levels in zip(
                kit["abilities"], catalog["rules"]["levels"]["rank_levels"], strict=True
            )
        },
        {name: tuple(line) for name, line in terrain["lanes"]},
        tuple(map(tuple, terrain["walls"])),
        tuple(map(tuple, terrain["bushes"])),
        {f["team"]: tuple(f["pos"]) for f in catalog["fountains"]},
        tuple(sorted(map(read_item, catalog["items"]), key=lambda item: item.cost)),
        tuple(catalog["rules"]["levels"]["xp_to_next"]),
        catalog["rules"]["shop"]["sell_refund_frac"],
        catalog["rules"]["structures"]["tower_range"],
        {c["name"]: tuple(c["level_order"]) for c in catalog["champions"]},
        tuple(tuple(c["pos"]) for c in catalog["camps"]),
        tuple(tuple(c["pos"]) for c in catalog["objectives"]),
        {s["name"]: (s["text"], s["cooldown"]) for s in catalog["summoners"]},
    )


def movement(row: Wire | None) -> Motion | None:
    """Translate a visible unit's movement and wind-up at this boundary."""
    if row is None:
        return None
    return Motion(
        tuple(row["heading"]),
        row["moving"],
        row["in_brush"],
        tuple(row["aim"]) if row["aim"] is not None else None,
        row["windup"],
        row["shield"],
        row["boosted"],
        row["resetting"],
        row["recalling"],
        CastBar(**row["casting"]) if row["casting"] else None,
    )


def effect_name(kind: Wire) -> str:
    """Give visible buffs and debuffs a useful name and intensity."""
    if kind["type"] == "mods":
        return modifier_text(kind["mods"])
    if kind["type"] == "shield":
        return f"Shield {kind['amount']:.0f} ·"
    if kind["type"] == "slow":
        return f"Slow {kind['amount']:.0%}"
    if kind["type"] == "burn":
        return f"Burn {kind['dps']:g}/s"
    return str(kind["type"]).replace("_", " ").title()


def champion(row: Wire, seat: int, team: str, cues: Wire, motion: Wire | None) -> Entity:
    """Keep the hitbox grounded while animating the body's parabolic rise."""
    progress = dict(cues["airborne"]).get(seat, 0.0)
    maximum = row["stats"]["max_hp"] if "stats" in row else row["max_hp"]
    return Entity(
        row["id"],
        "champion",
        row["champion"],
        team,
        tuple(row["pos"]),
        row["hp"],
        maximum,
        4 * 200 * progress * (1 - progress),
        statuses=tuple(s["type"] for s in motion["statuses"])
        if motion
        else tuple(s["kind"]["type"] for s in row.get("statuses", ())),
        motion=movement(motion),
        level=row["level"],
        equipment=tuple(
            Equipment(slot["item"], slot["count"]) if slot else None for slot in row["items"]
        ),
        mana=row["mana"],
        timers=tuple((effect_name(s["kind"]), s["secs_left"]) for s in row.get("statuses", ())),
        winding_up=seat in cues["winding_up"],
        dashing=seat in cues["dashing"],
        seat=seat,
    )


def unit(row: Wire, motion: Wire | None) -> Entity:
    """Preserve the engine's unit identity and type."""
    kind = row["kind"]["type"]
    return Entity(
        row["id"],
        kind,
        row["kind"].get("tier", row["kind"].get(kind, kind)),
        row["team"],
        tuple(row["pos"]),
        row["hp"],
        row["max_hp"],
        vulnerable=row.get("vulnerable", True),
        motion=movement(motion),
        winding_up=bool(motion and motion["windup"]),
        statuses=tuple(s["type"] for s in motion["statuses"]) if motion else (),
    )


def read_amount(row: Wire | None) -> SpellAmount | None:
    """Read the caster calculation, leaving utility spells without a numeric effect."""
    return SpellAmount(**row) if row is not None else None


def skills(me: Wire, kit: Wire, terrain: Map, previews: Wire) -> tuple[Ability, ...]:
    """Pair slots with live costs, timers and every rank at identical caster stats."""
    abilities = []
    for entry, rank, cooldown in zip(
        kit["abilities"], me["ranks"], me["cooldowns_secs"], strict=True
    ):
        name, slot = entry["name"], entry["slot"]
        shape = terrain.shapes[name]
        progression = tuple(
            RankValues(
                row["rank"],
                row["mana"],
                row["duration"],
                read_amount(row["amount"]),
                row["bonuses"],
            )
            for row in previews[slot]
        )
        current = progression[max(rank, 1) - 1]
        abilities.append(
            Ability(
                slot=slot,
                name=name,
                targeting=entry["targeting"],
                reach=entry["range"],
                rank=rank,
                cooldown=cooldown,
                mana=current.mana,
                description=entry["text"],
                duration=current.duration,
                radius=shape.radius,
                width=shape.width,
                cast_ticks=shape.cast_ticks,
                amount=current.amount,
                bonuses=current.bonuses,
                guide=terrain.guides[name],
                progression=progression,
            )
        )
    return tuple(abilities)


def observe(
    engine: Engine, seat: int, kits: dict[str, Wire], terrain: Map, *, farming: bool
) -> Player:
    """Read just one seat and its visibility-filtered transient cues."""
    data = engine.observe(seat, since=max(0, engine.tick - 40))
    cues = engine.cues(seat)
    me = data["me"]
    kit = kits[me["champion"]]
    team = data["team"]
    enemy = "red" if team == "blue" else "blue"
    motions = {m["actor"]: m for m in cues["motion"]}
    hero = champion(me, seat, team, cues, motions.get(me["id"]))
    entities = [hero]
    for group, side in (("allies", team), ("enemies", enemy)):
        entities.extend(
            champion(row, row["seat"], side, cues, motions.get(row["id"])) for row in data[group]
        )
    entities.extend(
        unit(row, motions.get(row["id"]))
        for row in data["units"] + data["structures"]
        if row["hp"] > 0
    )
    effects = [
        Effect(
            e["kind"],
            e["team"],
            tuple(e["pos"]),
            e["radius"],
            tuple(tuple(p) for p in e["outline"]),
            tuple(e["direction"]),
            e["owner"],
            e["target"],
            e["starts"],
            e["ends"],
            e["spell"],
        )
        for e in cues["effects"]
    ]
    effects.extend(Effect("ping", team, tuple(p["pos"]), 95.0, ()) for p in data["pings"])
    score = data["score"]["teams"]
    stats = me["stats"]
    return Player(
        seat,
        team,
        data["role"],
        data["tick"],
        hero,
        tuple(entities),
        tuple(effects),
        skills(me, kit, terrain, cues["abilities"]),
        me["mana"],
        stats["max_mana"],
        stats["attack_range"],
        stats["ad"],
        me["level"],
        me["skill_points"],
        me["gold"],
        me["ward_charges"],
        me["flash_cd_secs"],
        kit["summoner"],
        me["spell_cd_secs"],
        SpellAmount(**cues["spell_amount"]),
        me["recall_secs_left"],
        me["respawn_secs"],
        (score[0]["kills"], score[1]["kills"]),
        tuple(
            Cue(
                c["tick"],
                c["actor"],
                c["team"],
                tuple(c["from"]),
                tuple(c["to"]) if c["to"] is not None else None,
                c["action"],
                c["amount"],
                c["body"],
                c["kind"],
                c["counterpart"],
            )
            for c in cues["recent"]
        ),
        (score[0]["ember_stacks"], score[1]["ember_stacks"]),
        data["score"]["titan_blessing_secs"],
        tuple(unit(row, None) for row in data["structures"] if row["hp"] <= 0),
        ("practice" if farming else engine.outcome["winner"] or "draw") if engine.outcome else None,
        dict(cues["prices"]),
        cues["can_trade"],
        stats["attack_speed"],
        stats["ap"],
        stats["armor"],
        stats["mr"],
        stats["move_speed"],
        stats["ability_haste"],
        PersonalScore(**cues["personal"]),
        me["xp"],
    )
