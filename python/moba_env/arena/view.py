"""Typed player data. Only this boundary reads engine observation dictionaries."""

from dataclasses import dataclass
from typing import Any

from moba_env._core import Engine

from .camera import Camera, Point

Wire = dict[str, Any]


@dataclass(frozen=True)
class Ability:
    slot: str
    name: str
    targeting: str
    reach: float
    rank: int
    cooldown: float
    mana: float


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

    @property
    def fraction(self) -> float:
        """Return the bar fill fraction."""
        return self.health / self.maximum

    @property
    def bar_width(self) -> float:
        """Return the health bar width at reference resolution."""
        return 76.0 if self.kind == "champion" else 30.0 if self.kind == "minion" else 56.0

    @property
    def size(self) -> float:
        """Return model and selection scale in ground units."""
        return {"champion": 68.0, "minion": 36.0, "monster": 60.0, "ward": 25.0}.get(
            self.kind, 93.0
        )


@dataclass(frozen=True)
class Effect:
    kind: str
    team: str
    position: Point
    radius: float
    outline: tuple[Point, ...]


@dataclass(frozen=True)
class Item:
    identifier: str
    name: str
    cost: float


@dataclass(frozen=True)
class Map:
    size: float
    lanes: dict[str, tuple[Point, ...]]
    walls: tuple[tuple[Point, ...], ...]
    bushes: tuple[tuple[Point, ...], ...]
    fountains: dict[str, Point]
    items: tuple[Item, ...]
    tower_range: float
    level_orders: dict[str, tuple[str, ...]]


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
    items: tuple[str | None, ...]
    wards: int
    flash: float
    spell: str
    spell_cooldown: float
    recall: float | None
    respawn: float | None
    kills: tuple[int, int]


@dataclass(frozen=True)
class View:
    player: Player
    camera: Camera
    cursor: Point
    shopping: bool
    following: bool
    held: frozenset[str]
    feedback: str

    def bar_positions(self) -> dict[int, Point]:
        """Stack crowded health bars once using the same layout for labels and pixels."""
        screen = self.camera.display
        scale = screen.height / 540
        units = [
            u
            for u in self.player.entities
            if u.health > 0 and screen.contains(self.camera.project(u.position))
        ]
        positions: dict[int, Point] = {}
        occupied: list[tuple[float, float, float, float]] = []
        for unit in sorted(units, key=lambda u: -u.position[1]):
            x, y = self.bar_anchor(unit)
            radius = unit.bar_width * scale / 2
            height = (23 if unit.kind == "champion" else 10) * scale
            for other_x, other_y, width, above in sorted(occupied, key=lambda box: -box[1]):
                if abs(x - other_x) < radius + width and other_y - above < y < other_y + height:
                    y = other_y - above
            occupied.append((x, y, radius, height))
            positions[unit.identity] = (x, y)
        return positions

    def bar_anchor(self, unit: Entity) -> Point:
        """Return the shared screen anchor for the health bar and training label."""
        height = 4.1 if unit.kind in ("tower", "core_tower") else 2.8
        return self.camera.project(unit.position, unit.lift + unit.size * height)

    def scene_pixel(self, point: Point) -> bool:
        """Exclude opaque interface panels when picking or labeling scene anchors."""
        display = self.camera.display
        x, y = point
        scale = display.height / 540
        offset = abs(x - display.width / 2)
        return (
            display.contains(point)
            and display.map_click(point, 1.0) is None
            and not self.shopping
            and not (offset < 108 * scale and y < 31 * scale)
            and not (offset < 194 * scale and y > display.height - 87 * scale)
            and not (x < 180 * scale and y > display.height - 80 * scale)
        )

    def on_screen(self, unit: Entity) -> bool:
        """Test the unit's ground anchor against the playable viewport."""
        return unit.health > 0 and self.scene_pixel(self.camera.project(unit.position))


def read_map(engine: Engine, catalog: Wire) -> Map:
    """Load constant game data once per match."""
    terrain = engine.terrain()
    return Map(
        catalog["map_size"],
        {name: tuple(line) for name, line in terrain["lanes"]},
        tuple(map(tuple, terrain["walls"])),
        tuple(map(tuple, terrain["bushes"])),
        {f["team"]: tuple(f["pos"]) for f in catalog["fountains"]},
        tuple(Item(i["id"], i["name"], i["cost"]) for i in catalog["items"]),
        catalog["rules"]["structures"]["tower_range"],
        {c["name"]: tuple(c["level_order"]) for c in catalog["champions"]},
    )


def champion(row: Wire, seat: int, team: str, cues: Wire) -> Entity:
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
        statuses=tuple(s["kind"]["type"] for s in row.get("statuses", ())),
        winding_up=seat in cues["winding_up"],
        dashing=seat in cues["dashing"],
        seat=seat,
    )


def unit(row: Wire) -> Entity:
    """Preserve the engine's unit identity and type."""
    kind = row["kind"]["type"]
    return Entity(
        row["id"],
        kind,
        row["kind"].get(kind, kind),
        row["team"],
        tuple(row["pos"]),
        row["hp"],
        row["max_hp"],
        vulnerable=row.get("vulnerable", True),
    )


def skills(me: Wire, kit: Wire) -> tuple[Ability, ...]:
    """Pair ranks and timers with the catalog's named slots."""
    return tuple(
        Ability(
            a["slot"],
            a["name"],
            a["targeting"],
            a["range"],
            rank,
            cooldown,
            a["mana"][max(0, rank - 1)],
        )
        for a, rank, cooldown in zip(
            kit["abilities"], me["ranks"], me["cooldowns_secs"], strict=True
        )
    )


def observe(engine: Engine, seat: int, kits: dict[str, Wire]) -> Player:
    """Read just one seat and its visibility-filtered transient cues."""
    data = engine.observe(seat, since=max(0, engine.tick - 40))
    cues = engine.cues(seat)
    me = data["me"]
    kit = kits[me["champion"]]
    team = data["team"]
    enemy = "red" if team == "blue" else "blue"
    hero = champion(me, seat, team, cues)
    entities = [hero]
    for group, side in (("allies", team), ("enemies", enemy)):
        entities.extend(champion(row, row["seat"], side, cues) for row in data[group])
    entities.extend(unit(row) for row in data["units"] + data["structures"] if row["hp"] > 0)
    effects = [
        Effect(e["kind"], e["team"], e["pos"], e["radius"], tuple(e["outline"]))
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
        skills(me, kit),
        me["mana"],
        stats["max_mana"],
        stats["attack_range"],
        stats["ad"],
        me["level"],
        me["skill_points"],
        me["gold"],
        tuple(item["item"] if item else None for item in me["items"]),
        me["ward_charges"],
        me["flash_cd_secs"],
        kit["summoner"],
        me["spell_cd_secs"],
        me["recall_secs_left"],
        me["respawn_secs"],
        (score[0]["kills"], score[1]["kills"]),
    )
