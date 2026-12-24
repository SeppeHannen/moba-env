"""Typed projections of the public engine views used for spectator reconstruction."""

from msgspec import Struct

from moba_env.recording import Objective, Point, Side, Slot

from .interface import Role


class Ability(Struct):
    slot: Slot
    name: str
    text: str
    cooldown: list[float]


class Champion(Struct):
    name: str
    abilities: list[Ability]
    summoner: str


class Spell(Struct):
    name: str
    text: str


class Participant(Struct):
    seat: int
    champion: str
    team: Side
    role: Role


class Pit(Struct):
    name: Objective
    pos: Point


class Equipment(Struct):
    id: str
    name: str


class Catalog(Struct):
    seats: list[Participant]
    champions: list[Champion]
    summoners: list[Spell]
    objectives: list[Pit]
    items: list[Equipment]
    ticks_per_sec: int
    map_size: float


class Statistics(Struct):
    max_hp: float
    max_mana: float
    ad: float
    ap: float
    armor: float
    mr: float
    attack_speed: float
    move_speed: float
    ability_haste: float
    attack_range: float


class InventorySlot(Struct):
    item: str
    count: int


class NamedVariant(Struct):
    type: str


class Status(Struct):
    kind: NamedVariant
    secs_left: float


class ChampionView(Struct):
    pos: Point
    hp: float
    mana: float
    stats: Statistics
    level: int
    gold: float
    respawn_secs: float | None
    recall_secs_left: float | None
    ranks: tuple[int, int, int, int]
    cooldowns_secs: tuple[float, float, float, float]
    flash_cd_secs: float
    spell_cd_secs: float
    items: list[InventorySlot | None]
    statuses: list[Status]
    order: NamedVariant


class Observation(Struct):
    seat: int
    me: ChampionView
