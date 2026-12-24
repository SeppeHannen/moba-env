"""Format 1 shared by FileRecorder and consumers of verified replay files.

Tags are the existing wire names. Only the codec needs to handle raw JSON lines.
"""

from collections.abc import Iterator
from pathlib import Path
from typing import Literal

import msgspec
from msgspec import Struct

Side = Literal["blue", "red"]
Lane = Literal["top", "mid", "bot"]
Objective = Literal["ember", "titan"]
Slot = Literal["Q", "W", "E", "R"]
Point = tuple[float, float]


class WireValue(Struct, forbid_unknown_fields=True):
    """Reject unmodeled wire fields instead of silently dropping recorded data."""


class Participant(WireValue):
    kind: Literal["llm", "bot", "stub"]
    label: str


class Header(WireValue, tag="header"):
    format: Literal[1]
    seed: int
    max_game_secs: int
    rules_version: int
    map_version: int
    balance_version: int
    engine_version: str
    harness_version: int
    config: str
    seats: list[Participant]


class Hold(WireValue, tag="hold"):
    pass


class MoveTo(WireValue, tag="move_to"):
    point: Point


class AttackUnit(WireValue, tag="attack_unit"):
    target: int
    cast: list[Slot]


class AttackMove(WireValue, tag="attack_move"):
    point: Point


class Farm(WireValue, tag="farm"):
    lane: Lane


class Push(WireValue, tag="push"):
    lane: Lane


class ClearCamp(WireValue, tag="clear_camp"):
    camp: str


class TakeObjective(WireValue, tag="take_objective"):
    objective: Objective


class Follow(WireValue, tag="follow"):
    ally: int


class Retreat(WireValue, tag="retreat"):
    pass


class Cast(WireValue, tag="cast", omit_defaults=True):
    ability: Slot
    unit: int | None = None
    point: Point | None = None


class Flash(WireValue, tag="flash"):
    point: Point


class Smite(WireValue, tag="smite"):
    target: int


class Heal(WireValue, tag="heal"):
    pass


class Recall(WireValue, tag="recall"):
    pass


class Buy(WireValue, tag="buy"):
    item: str


class Sell(WireValue, tag="sell"):
    item: str


class UsePotion(WireValue, tag="use_potion"):
    pass


class LevelUp(WireValue, tag="level_up"):
    ability: Slot


class PlaceWard(WireValue, tag="place_ward"):
    point: Point
    kind: Literal["stealth", "sentry"]


class Ping(WireValue, tag="ping"):
    point: Point
    kind: Literal["danger", "on_my_way", "assist", "objective"]


Order = (
    Hold
    | MoveTo
    | AttackUnit
    | AttackMove
    | Farm
    | Push
    | ClearCamp
    | TakeObjective
    | Follow
    | Retreat
)
Action = Cast | Flash | Smite | Heal | Recall | Buy | Sell | UsePotion | LevelUp | PlaceWard | Ping


class Entry(WireValue):
    tick: int
    seat: int
    source: str
    command: Order | Action
    result: str | None


class Commands(WireValue, tag="commands"):
    tick: int
    entries: list[Entry]


class Outcome(WireValue):
    winner: Side | None
    reason: Literal["core_destroyed", "time_cap"]
    tick: int


class Structure(WireValue, omit_defaults=True):
    type: Literal["tower", "core_tower", "barracks", "core"]
    lane: Lane | None = None
    tier: Literal["outer", "inner", "base"] | None = None
    index: int | None = None


class ChampionKilled(WireValue, tag="champion_killed"):
    victim: int
    killer: int | None
    assists: list[int]


class StructureDestroyed(WireValue, tag="structure_destroyed"):
    team: Side
    kind: Structure
    by: int | None


class ObjectiveSpawned(WireValue, tag="objective_spawned"):
    objective: Objective


class ObjectiveKilled(WireValue, tag="objective_killed"):
    objective: Objective
    team: Side
    by: int | None


class BarracksRespawned(WireValue, tag="barracks_respawned"):
    team: Side
    lane: Lane


class GameOver(WireValue, tag="game_over"):
    outcome: Outcome


class Event(WireValue, tag="event"):
    tick: int
    event: (
        ChampionKilled
        | StructureDestroyed
        | ObjectiveSpawned
        | ObjectiveKilled
        | BarracksRespawned
        | GameOver
    )


class UnitState(WireValue):
    id: int
    team: Side | None
    pos: Point
    hp: float
    max_hp: float
    alive: bool


class Champion(UnitState, tag_field="kind", tag="champion"):
    seat: int
    champion: str
    level: int


class Building(UnitState, tag_field="kind", tag="structure"):
    structure: Structure


class Minion(UnitState, tag_field="kind", tag="minion"):
    minion: str
    lane: Lane


class Monster(UnitState, tag_field="kind", tag="monster"):
    monster: str


class Ward(UnitState, tag_field="kind", tag="ward"):
    ward: str
    owner: int


class TeamStats(WireValue):
    gold_earned: float
    xp: float
    kills: int
    structures_destroyed: int
    ember_stacks: int
    titans: int


class ObjectiveState(WireValue):
    objective: Objective
    alive: bool
    respawn_secs: float | None


class Snapshot(WireValue, tag="snapshot"):
    tick: int
    game_secs: float
    hash: int
    units: list[Champion | Building | Minion | Monster | Ward]
    teams: list[TeamStats]
    objectives: list[ObjectiveState]


class SeatStats(WireValue):
    kills: int
    deaths: int
    assists: int
    minion_kills: int
    monster_kills: int
    damage_to_champions: float
    gold_earned: float
    objectives: int
    commands_issued: int
    commands_rejected: int


class End(WireValue, tag="end"):
    outcome: Outcome
    seat_stats: list[SeatStats]


class Aborted(WireValue, tag="aborted"):
    reason: str
    tick: int
    seat_stats: list[SeatStats]


Record = Header | Snapshot | Commands | Event | End | Aborted


def records(path: Path) -> Iterator[Record]:
    """Stream without materializing the full match or leaking untyped JSON to callers."""
    decoder = msgspec.json.Decoder(Record)
    with path.open("rb") as stream:
        for number, line in enumerate(stream, 1):
            try:
                yield decoder.decode(line)
            except msgspec.DecodeError as error:
                raise ValueError(f"{path}:{number}: {error}") from error
