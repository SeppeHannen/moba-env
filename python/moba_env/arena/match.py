"""Tick ownership for human, model, baseline and recorded inputs."""

from collections.abc import Mapping
from typing import TYPE_CHECKING, Protocol

if TYPE_CHECKING:
    from .render import Renderer
from msgspec import Struct

from moba_env._core import Engine

from .camera import Display
from .controls import Controls, Input, Inputs
from .view import Map, Player, View, observe, read_map


class Settings(Struct, frozen=True, forbid_unknown_fields=True):
    seed: int = 1
    seconds: int = 2400
    display: Display = Display()
    visual_seed: int = 1


class Driver(Protocol):
    def due(self, seat: int, tick: int) -> bool:
        """Report whether this driver needs a sample at this boundary."""
        ...

    def decide(self, view: View, terrain: Map) -> Inputs:
        """Return the next physical events for this player."""
        ...


class Result(Struct, frozen=True):
    seat: int
    index: int
    rejected: str | None


class Step(Struct, frozen=True, forbid_unknown_fields=True, tag=True):
    tick: int
    inputs: dict[int, Inputs]
    actions: tuple[Result, ...]


class Performance(Struct, frozen=True):
    seat: int
    kills: int
    deaths: int
    minion_kills: int


class Match:
    def __init__(self, settings: Settings, drivers: Mapping[int, Driver] | None = None) -> None:
        """Create a player match with one control state per catalog seat."""
        self._renderer: Renderer | None = None
        self.settings = settings
        self._engine = Engine(settings.seed, max_game_secs=settings.seconds, player_controls=True)
        catalog = self._engine.catalog()
        self.terrain = read_map(self._engine, catalog)
        self._kits = {c["name"]: c for c in catalog["champions"]}
        screen = settings.display
        self._controls = {
            s["seat"]: Controls(screen, (screen.width / 2, screen.height / 2))
            for s in catalog["seats"]
        }
        self._drivers = dict(drivers or {})
        if not self._drivers.keys() <= self._controls.keys():
            raise ValueError("Expected a driver for an existing seat")
        self._players: dict[int, Player] = {}

    @property
    def tick(self) -> int:
        """Return the next boundary to execute."""
        return self._engine.tick

    @property
    def outcome(self) -> dict[str, object] | None:
        """Return the public final result, or None while playing."""
        result = self._engine.outcome
        return dict(result) if result else None

    def performance(self, seat: int) -> Performance:
        """Read individual evaluation counters outside the policy observation."""
        if seat not in self._controls:
            raise ValueError("Expected an existing seat")
        row = self._engine.seat_stats()[seat]
        return Performance(seat, row["kills"], row["deaths"], row["minion_kills"])

    def fingerprint(self) -> int:
        """Return a verification hash for the recorder only."""
        return self._engine.state_hash()

    def view(self, seat: int) -> View:
        """Read a seat once per tick, including its current camera."""
        if seat not in self._players:
            self._players[seat] = observe(self._engine, seat, self._kits)
        return self._controls[seat].view(self._players[seat])

    def pixels(self, seat: int) -> bytes:
        """Render the current seat without advancing time or exposing the engine."""
        from .landscape import fog_points
        from .render import Renderer

        if self._renderer is None:
            self._renderer = Renderer(
                self.terrain, self.settings.display, self.settings.visual_seed
            )
        view = self.view(seat)
        return self._renderer.draw(view, self._engine.sight(seat, fog_points(view.camera)))

    def step(self, inputs: Mapping[int, Inputs]) -> Step:
        """Collect every decision before applying any, then advance exactly once."""
        if self.outcome:
            raise RuntimeError("The match has ended")
        if not inputs.keys() <= self._controls.keys() or inputs.keys() & self._drivers.keys():
            raise ValueError("Expected input only for externally driven seats")
        events = dict(inputs)
        for seat, driver in self._drivers.items():
            if driver.due(seat, self.tick):
                events[seat] = driver.decide(self.view(seat), self.terrain)
        self._validate(events)
        tick = self.tick
        results = self._execute(events)
        self._engine.advance(1)
        self._engine.drain_command_log()
        self._players.clear()
        return Step(tick, events, results)

    def _validate(self, events: dict[int, Inputs]) -> None:
        """Reject malformed input batches before mutating any seat."""
        for batch in events.values():
            for event in batch:
                if not isinstance(event, Input):
                    raise TypeError("Expected physical Input events")
                if event.pixel is not None and not self.settings.display.contains(event.pixel):
                    raise ValueError("Expected a pixel inside the display")

    def _execute(self, events: dict[int, Inputs]) -> tuple[Result, ...]:
        """Resolve inputs against pre-action views in stable seat order."""
        active = {
            seat: self.view(seat).player
            for seat, controls in self._controls.items()
            if events.get(seat) or controls.held.intersection(("left", "right", "up", "down"))
        }
        results = []
        for seat, player in active.items():
            controls = self._controls[seat]
            for index, event in enumerate(events.get(seat, ())):
                command = controls.apply(event, player, self.terrain)
                if command:
                    reason = self._engine.issue(seat, command)
                    controls.feedback = reason or ""
                    results.append(Result(seat, index, reason))
            if controls.held.intersection(("left", "right", "up", "down")):
                controls.pan(player, self.terrain.size)
        return tuple(results)
