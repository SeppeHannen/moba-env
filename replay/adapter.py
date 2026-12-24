"""Reconstruct spectator frames from the engine's public views."""

from collections.abc import Iterator
from pathlib import Path
from typing import Final, assert_never

import msgspec

from moba_env import Engine, recording

from . import observations
from .interface import (
    Effect,
    Frame,
    Item,
    Match,
    Objective,
    Player,
    Seat,
    Side,
    Skill,
    SkillState,
    Slot,
    Team,
    Unit,
    Versions,
)
from .terrain import terrain
from .timeline import Timeline, highlights, read_timeline

# The Rust binding specifies these two arrays positionally. Label them here, once.
ABILITY_SLOTS: Final[tuple[recording.Slot, ...]] = ("Q", "W", "E", "R")
TEAM_ORDER: Final[tuple[Side, ...]] = ("blue", "red")


def roster(catalog: observations.Catalog) -> dict[int, Seat]:
    """Associate each seat with its champion, abilities and summoner spells."""
    champions = {champion.name: champion for champion in catalog.champions}
    spells = {spell.name: spell for spell in catalog.summoners}
    seats: dict[int, Seat] = {}
    for participant in catalog.seats:
        champion = champions[participant.champion]
        abilities = {ability.slot: ability for ability in champion.abilities}
        skills = [
            Skill(slot, abilities[slot].name, abilities[slot].text, len(abilities[slot].cooldown))
            for slot in ABILITY_SLOTS
        ]
        skills.extend(
            [
                Skill("D", "Flash", spells["flash"].text, 1),
                Skill("F", champion.summoner.title(), spells[champion.summoner].text, 1),
            ]
        )
        seats[participant.seat] = Seat(
            participant.seat, champion.name.title(), participant.role, participant.team, skills
        )
    return seats


def skill_states(view: observations.ChampionView) -> dict[Slot, SkillState]:
    """Label ranks and remaining cooldowns by their actual ability keys."""
    skills: dict[Slot, SkillState] = {
        slot: SkillState(rank, cooldown)
        for slot, rank, cooldown in zip(ABILITY_SLOTS, view.ranks, view.cooldowns_secs, strict=True)
    }
    skills["D"] = SkillState(1, view.flash_cd_secs)
    skills["F"] = SkillState(1, view.spell_cd_secs)
    return skills


def player(
    observation: observations.Observation, score: recording.SeatStats, items: dict[str, str]
) -> Player:
    """Combine the champion's private state and its recorded performance for spectators."""
    view = observation.me
    statistics = view.stats
    return Player(
        seat=observation.seat,
        position=view.pos,
        health=view.hp,
        maximum_health=statistics.max_hp,
        mana=view.mana,
        maximum_mana=statistics.max_mana,
        level=view.level,
        gold=view.gold,
        respawn_seconds=view.respawn_secs,
        recall_seconds=view.recall_secs_left,
        kills=score.kills,
        deaths=score.deaths,
        assists=score.assists,
        farm=score.minion_kills + score.monster_kills,
        damage=score.damage_to_champions,
        earned=score.gold_earned,
        order=view.order.type.replace("_", " "),
        skills=skill_states(view),
        statistics={
            "Attack damage": statistics.ad,
            "Ability power": statistics.ap,
            "Armor": statistics.armor,
            "Magic resist": statistics.mr,
            "Attack speed": statistics.attack_speed,
            "Move speed": statistics.move_speed,
            "Ability haste": statistics.ability_haste,
            "Attack range": statistics.attack_range,
        },
        items=[Item(items[item.item], item.count) for item in view.items if item is not None],
        effects=[
            Effect(status.kind.type.replace("_", " "), status.secs_left) for status in view.statuses
        ],
    )


def units(snapshot: recording.Snapshot) -> Iterator[Unit]:
    """Supply map symbols for living units other than the separately drawn champions."""
    for unit in snapshot.units:
        if not unit.alive:
            continue
        match unit:
            case recording.Champion():
                continue
            case recording.Building():
                yield Unit(
                    unit.structure.type,
                    unit.team,
                    unit.pos,
                    unit.hp,
                    unit.max_hp,
                    unit.structure.type,
                )
            case recording.Monster():
                yield Unit(
                    "objective" if unit.monster in ("ember", "titan") else "monster",
                    unit.team,
                    unit.pos,
                    unit.hp,
                    unit.max_hp,
                    unit.monster.title(),
                )
            case recording.Minion():
                yield Unit("minion", unit.team, unit.pos, unit.hp, unit.max_hp, unit.minion)
            case recording.Ward():
                yield Unit("ward", unit.team, unit.pos, unit.hp, unit.max_hp, unit.ward)
            case _:
                assert_never(unit)


def advance(engine: Engine, commands: list[recording.Entry]) -> None:
    """Apply the recorded commands in issue order and simulate one tick."""
    for entry in commands:
        result = engine.issue(entry.seat, msgspec.to_builtins(entry.command), source=entry.source)
        if result != entry.result:
            raise ValueError(
                f"Tick {engine.tick}: expected command result {entry.result!r}, received {result!r}"
            )
    engine.drain_command_log()
    engine.advance(1)


class MobaReplay:
    """Expose a verified recording as a stream of pre-command spectator states."""

    metadata: Match

    def __init__(self, path: Path, binary: Path) -> None:
        """Load a verified match and prepare its spectator metadata."""
        self._timeline: Timeline = read_timeline(path)
        header = self._timeline.header
        catalog = msgspec.convert(self._engine().catalog(), observations.Catalog)
        seats = roster(catalog)
        self._items = {item.id: item.name for item in catalog.items}
        self._positions = {pit.name: pit.pos for pit in catalog.objectives}
        self.metadata = Match(
            seed=str(header.seed),
            ticks_per_second=catalog.ticks_per_sec,
            last_tick=self._timeline.outcome.tick,
            winner=self._timeline.outcome.winner,
            size=catalog.map_size,
            seats=seats,
            terrain=terrain(binary),
            events=list(highlights(self._timeline.events, seats)),
            versions=Versions(
                header.engine_version,
                header.rules_version,
                header.map_version,
                header.balance_version,
            ),
        )

    def _engine(self) -> Engine:
        """Create a fresh simulation without autonomous players."""
        header = self._timeline.header
        return Engine(header.seed, max_game_secs=header.max_game_secs)

    def _frame(self, engine: Engine, snapshot: recording.Snapshot) -> Frame:
        """Attach seat, side and objective identities at the engine boundary."""
        scores = msgspec.convert(engine.seat_stats(), list[recording.SeatStats])
        players: dict[int, Player] = {}
        for number in self.metadata.seats:
            observation = msgspec.convert(
                engine.observe(number, engine.tick), observations.Observation
            )
            players[number] = player(observation, scores[number], self._items)
        return Frame(
            tick=snapshot.tick,
            players=players,
            teams=[
                Team(side, team.kills, team.gold_earned, team.structures_destroyed)
                for side, team in zip(TEAM_ORDER, snapshot.teams, strict=True)
            ],
            units=list(units(snapshot)),
            objectives=[
                Objective(
                    state.objective.title(), self._positions[state.objective], state.respawn_secs
                )
                for state in snapshot.objectives
            ],
        )

    def frames(self) -> Iterator[Frame]:
        """Replay the match from zero, checking every recorded state hash."""
        engine = self._engine()
        for tick in range(self.metadata.last_tick + 1):
            snapshot = msgspec.convert(engine.snapshot(), recording.Snapshot)
            if (
                tick in self._timeline.checkpoints
                and snapshot.hash != self._timeline.checkpoints[tick]
            ):
                raise ValueError(
                    f"Expected the recorded state hash at tick {tick}, received {snapshot.hash}"
                )
            yield self._frame(engine, snapshot)
            if tick < self.metadata.last_tick:
                advance(engine, self._timeline.commands[tick])
