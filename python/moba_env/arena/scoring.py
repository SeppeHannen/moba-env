"""Reconcile a recorded farming drill after play. Nothing here is an actor input."""

from collections import Counter
from dataclasses import dataclass, field
from typing import TextIO

import msgspec

from moba_env._core import TICKS_PER_SEC

from .match import Match, Result, Settings, Step
from .recording import playback


@dataclass(frozen=True)
class Command:
    tick: int
    result: Result
    minion: int | None


class Target(msgspec.Struct):
    unit: int
    observed: int
    in_range: bool


class Fact(msgspec.Struct, tag_field="kind", tag=str.lower, forbid_unknown_fields=True):
    tick: int
    unit: int


class Spawn(Fact):
    wave: int
    body: str


class Windup(Fact):
    pass


class Release(Fact):
    pass


class Contact(Fact):
    pass


class Damage(Fact):
    source: int
    player: bool
    lost: float
    slot: str | None
    release: int | None
    command: Command | None = None


class Death(Fact):
    killer: str
    gold: float


class Boundary(msgspec.Struct):
    passive: float
    preparing: int | None
    targets: list[Target]
    facts: list[Spawn | Windup | Release | Contact | Damage | Death]


@dataclass
class Attack:
    unit: int
    start: int
    command: Command | None
    release: int | None = None
    impact: int | None = None
    end: int | None = None
    outcome: str = "unresolved"


@dataclass
class Minion:
    wave: int
    body: str
    spawn: int
    observed: int | None = None
    first_window: int | None = None
    windows: int = 0
    death: int | None = None
    killer: str = "surviving"
    gold: float = 0
    hits: list[Damage] = field(default_factory=list)
    attacks: list[Attack] = field(default_factory=list)


@dataclass(frozen=True)
class Counts:
    spawned: int
    opportunities: int
    secured: int
    gold: float
    no_attack: int
    unattended: int
    survivors: int
    attacks: dict[str, int]
    ticks: int
    cs_per_minute: float
    passive_income: float


@dataclass(frozen=True)
class Report:
    settings: Settings
    tick: int
    end: str
    fingerprint: int
    engine_cs: int
    rejected: int
    totals: Counts
    waves: dict[int, Counts]
    minions: dict[int, Minion]
    commands: list[Command]


def summarize(units: list[Minion], ticks: int, passive: float) -> Counts:
    """Count distinct victims separately from repeated attacks on the same unit."""
    lost = [u for u in units if u.death and u.killer != "player"]
    secured = sum(u.killer == "player" for u in units)
    return Counts(
        len(units),
        sum(u.windows > 0 for u in units),
        secured,
        sum(u.gold for u in units),
        sum(bool(u.windows) and not u.attacks and not any(h.player for h in u.hits) for u in lost),
        sum(not u.windows for u in lost),
        sum(u.death is None for u in units),
        dict(Counter(a.outcome for u in units for a in u.attacks)),
        ticks,
        secured * 60 * TICKS_PER_SEC / ticks if ticks else 0.0,
        passive,
    )


class Review:
    """Associate engine facts with the standing order that started each windup."""

    def __init__(self) -> None:
        """Start an empty evaluation for a single recording."""
        self.units: dict[int, Minion] = {}
        self.commands: list[Command] = []
        self.identities: dict[int, int] = {}
        self.order: Command | None = None
        self.spells: dict[str, list[Command]] = {}
        self.periods: dict[int, tuple[int, float]] = {}
        self.passive = 0.0
        self.preparing: Attack | None = None
        self.flying: list[Attack] = []

    def issued(self, step: Step) -> None:
        """Use the verified pre-step screen pick even when the target dies that tick."""
        for result in step.actions:
            unit = self.identities.get(result.target) if result.target is not None else None
            command = Command(step.tick, result, unit)
            self.commands.append(command)
            if result.rejected is not None:
                continue
            if result.action == "cast" and result.ability:
                self.spells.setdefault(result.ability, []).append(command)
            if (
                result.action == "attack_unit"
                and self.order
                and self.order.result.target == result.target
            ):
                continue  # reissuing a standing attack leaves it in force
            if result.action in (
                "attack_unit",
                "attack_move",
                "move_to",
                "hold",
                "recall",
            ):
                self.order = command

    def observe(self, match: Match, seat: int, boundary: Boundary) -> None:
        """Apply combat events first, then count opportunities at the new boundary."""
        for fact in boundary.facts:
            if (
                isinstance(fact, Death)
                and self.preparing
                and boundary.preparing != self.preparing.unit
            ):
                # A stop and lethal damage can occur on the same tick.
                self.cancel(fact.tick)
            self.event(fact)
        self.passive = boundary.passive
        if self.preparing and boundary.preparing != self.preparing.unit:
            self.cancel(match.tick)
        if not boundary.targets:
            return
        view = match.view(seat)
        visible = {
            u.identity for u in view.player.entities if u.kind == "minion" and view.on_screen(u)
        }
        for target in boundary.targets:
            self.identities[target.observed] = target.unit
            unit = self.units[target.unit]
            unit.observed = target.observed
            if target.in_range and target.observed in visible and not match.outcome:
                if unit.first_window is None:
                    unit.first_window = match.tick
                unit.windows += 1

    def cancel(self, tick: int) -> None:
        """Close the old preparation even if another starts in the same step."""
        if self.preparing:
            self.preparing.outcome = "canceled"
            self.preparing.end = tick
            self.preparing = None

    def event(self, fact: Fact) -> None:
        """Keep launched shots independent from subsequent orders and recovery."""
        key = fact.unit
        if isinstance(fact, Spawn):
            # Partition elapsed time once, giving the opening walk to wave one.
            self.periods.setdefault(
                fact.wave, (0, 0.0) if fact.wave == 1 else (fact.tick - 1, self.passive)
            )
            self.units[key] = Minion(fact.wave, fact.body, fact.tick)
            return
        unit = self.units[key]
        if isinstance(fact, Windup):
            self.cancel(fact.tick)
            self.preparing = Attack(key, fact.tick - 1, self.order)
            unit.attacks.append(self.preparing)
        elif isinstance(fact, Release):
            if not self.preparing or self.preparing.unit != key:
                raise ValueError("Release without a matching windup")
            self.preparing.release = fact.tick
            self.flying.append(self.preparing)
            self.preparing = None
        elif isinstance(fact, Contact):
            shot = next(a for a in self.flying if a.unit == key)
            self.flying.remove(shot)
            shot.impact = shot.end = fact.tick
            shot.outcome = "nonlethal"
        elif isinstance(fact, Damage):
            if fact.player and fact.slot and fact.release:
                # A slot cannot be cast again during preparation. Projectiles and
                # zones retain their release boundary even after the next cast.
                fact.command = next(
                    c for c in reversed(self.spells[fact.slot]) if c.tick < fact.release
                )
            unit.hits.append(fact)
        elif isinstance(fact, Death):
            self.settle(unit, fact)

    def settle(self, unit: Minion, fact: Death) -> None:
        """Distinguish a missed deadline from contact in the simultaneous lethal batch."""
        unit.death, unit.killer, unit.gold = fact.tick, fact.killer, fact.gold
        for attack in unit.attacks:
            if attack.impact == fact.tick:
                attack.outcome = "lethal_contact" if fact.killer == "player" else "shared_contact"
            elif attack.end is None:
                attack.end = fact.tick
                if attack.release is None:
                    attack.outcome = "died_before_release"
                    self.preparing = None
                else:
                    attack.outcome = "died_in_flight"
                    self.flying.remove(attack)

    def finish(self, match: Match, seat: int) -> Report:
        """Report selected lane results separately from all-lane engine credit."""
        units = list(self.units.values())
        totals = summarize(units, match.tick, self.passive)
        waves = {}
        for wave, (start, income) in self.periods.items():
            stop, end_income = self.periods.get(wave + 1, (match.tick, self.passive))
            waves[wave] = summarize(
                [u for u in units if u.wave == wave], stop - start, end_income - income
            )
        return Report(
            match.settings,
            match.tick,
            str(match.outcome["reason"]) if match.outcome else "partial",
            match.fingerprint(),
            match.performance(seat).minion_kills,
            sum(c.result.rejected is not None for c in self.commands),
            totals,
            waves,
            self.units,
            self.commands,
        )


def score(stream: TextIO) -> Report:
    """Replay from tick zero, verifying every input result before returning diagnostics."""
    review = Review()
    frames = playback(stream, review.issued)
    game = next(frames)
    drill = game.settings.drill
    if not drill:
        raise ValueError("Expected a farming recording")
    for game in frames:
        boundary = msgspec.convert(game.drill_boundary(), type=Boundary)
        review.observe(game, drill.seat, boundary)
    return review.finish(game, drill.seat)
