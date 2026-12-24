"""Spectator contract. All names and identifiers are supplied by the producer."""

from collections.abc import Iterable
from typing import Literal, Protocol

from msgspec import Struct

Side = Literal["blue", "red"]
Role = Literal["top", "jungle", "mid", "bot", "support"]
Slot = Literal["Q", "W", "E", "R", "D", "F"]
Point = tuple[float, float]
EventKind = Literal["kill", "objective", "structure"]


class Skill(Struct):
    key: Slot
    name: str
    description: str
    levels: int


class Seat(Struct):
    number: int
    name: str
    role: Role
    side: Side
    skills: list[Skill]


class ReplayEvent(Struct):
    tick: int
    kind: EventKind
    label: str
    side: Side | None
    seat: int | None


class Terrain(Struct):
    """Polygons in the map renderer's 1200 by 1200 coordinate system."""

    lanes: list[list[Point]]
    walls: list[list[Point]]
    brush: list[list[Point]]


class Versions(Struct):
    engine: str
    rules: int
    map: int
    balance: int


class Match(Struct):
    seed: str
    ticks_per_second: int
    last_tick: int
    winner: Side | None
    size: float
    terrain: Terrain
    seats: dict[int, Seat]
    events: list[ReplayEvent]
    versions: Versions


class SkillState(Struct):
    rank: int
    cooldown_seconds: float


class Item(Struct):
    name: str
    count: int


class Effect(Struct):
    name: str
    seconds_left: float


class Player(Struct):
    seat: int
    position: Point
    health: float
    maximum_health: float
    mana: float
    maximum_mana: float
    level: int
    gold: float
    respawn_seconds: float | None
    recall_seconds: float | None
    kills: int
    deaths: int
    assists: int
    farm: int
    damage: float
    earned: float
    order: str
    skills: dict[Slot, SkillState]
    statistics: dict[str, float]
    items: list[Item]
    effects: list[Effect]


class Team(Struct):
    side: Side
    kills: int
    gold: float
    structures: int


class Unit(Struct):
    kind: Literal[
        "tower", "core_tower", "barracks", "core", "minion", "ward", "monster", "objective"
    ]
    side: Side | None
    position: Point
    health: float
    maximum_health: float
    name: str


class Objective(Struct):
    name: str
    position: Point
    respawn_seconds: float | None


class Frame(Struct):
    tick: int
    players: dict[int, Player]
    teams: list[Team]
    units: list[Unit]
    objectives: list[Objective]


class ReplaySource(Protocol):
    metadata: Match

    def frames(self) -> Iterable[Frame]:
        """Yield one state per tick from zero through the final tick, inclusive."""
        ...


class Replay(Struct):
    """One offline document with independently compressed blocks of consecutive frames."""

    schema: Literal[2]
    match: Match
    frames_per_block: int
    blocks: list[str]
