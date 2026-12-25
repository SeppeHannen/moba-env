"""Tick ownership for human, model, baseline and recorded inputs."""

from collections.abc import Callable, Mapping
from threading import local
from typing import Protocol

from msgspec import Struct

from moba_env._core import Engine

from .camera import Display, Point
from .controls import Controls, Input, Inputs
from .fog import Fog, sample_fog
from .view import Map, Player, View, Wire, observe, read_map

DRILL_SECONDS = 420
PRESENTATION = "basin-14 / assets-5"


class Drill(Struct, frozen=True, forbid_unknown_fields=True):
    seat: int
    lane: str

    def __post_init__(self) -> None:
        """Validate a single active seat and one of the public lane names."""
        if self.seat not in range(10) or self.lane not in ("top", "mid", "bot"):
            raise ValueError("Expected seat 0–9 and lane top, mid or bot")


class Settings(Struct, frozen=True, forbid_unknown_fields=True):
    seed: int = 1
    seconds: int = 2400
    display: Display = Display()
    visual_seed: int = 1
    drill: Drill | None = None

    def __post_init__(self) -> None:
        """Require a reproducible material seed for all observation modes."""
        if not 0 <= self.visual_seed < 2**64:
            raise ValueError("Expected an unsigned 64-bit visual seed")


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
    action: str
    pixel: Point
    target: int | None
    ability: str | None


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
        self._renderers = local()
        self.settings = settings
        self._engine = Engine(settings.seed, max_game_secs=settings.seconds, player_controls=True)
        if settings.drill:
            self._engine.start_drill(settings.drill.seat, settings.drill.lane)
        catalog = self._engine.catalog()
        self.terrain = read_map(self._engine.terrain(), catalog)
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
        self._active = {settings.drill.seat} if settings.drill else set(self._controls)
        if not self._drivers.keys() <= self._active:
            raise ValueError("Only the selected seat can drive a farming drill")

    def drill_boundary(self) -> Wire:
        """Return privileged replay facts separately from all observations."""
        return self._engine.drill_boundary()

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
            self._players[seat] = observe(
                self._engine,
                seat,
                self._kits,
                self.terrain,
                farming=self.settings.drill is not None,
            )
        return self._controls[seat].view(self._players[seat])

    def scene(self, seat: int) -> tuple[View, Fog]:
        """Detach a seat snapshot and its fog samples before advancing simulation."""
        view = self.view(seat)
        return view, sample_fog(view.camera, lambda points: self._engine.sight(seat, points))

    def pixels(self, seat: int) -> bytes:
        """Render the current seat without advancing time or exposing the engine."""
        return self.defer_pixels(seat)()

    def defer_pixels(self, seat: int) -> Callable[[], bytes]:
        """Freeze only player data now and allow a drawing worker to finish later."""
        view, fog = self.scene(seat)
        renderers = self._renderers
        terrain, settings = self.terrain, self.settings

        def draw() -> bytes:
            """Keep GPU contexts, fonts and other drawing resources on their owner thread."""
            from .render import Renderer

            if not hasattr(renderers, "renderer"):
                renderers.renderer = Renderer(terrain, settings.display, settings.visual_seed)
            rgb: bytes = renderers.renderer.draw(view, fog)
            return rgb

        return draw

    def step(self, inputs: Mapping[int, Inputs]) -> Step:
        """Collect every decision before applying any, then advance exactly once."""
        if self.outcome:
            raise RuntimeError("The match has ended")
        if not inputs.keys() <= self._active or inputs.keys() & self._drivers.keys():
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
        # Clear even on unobserved ticks so inspection cannot follow a target through fog.
        for seat, controls in self._controls.items():
            if controls.selected is not None and self.view(seat).inspected is None:
                controls.selected = None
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
            if events.get(seat) or controls.panning
        }
        results = []
        for seat, player in active.items():
            controls = self._controls[seat]
            for index, event in enumerate(events.get(seat, ())):
                command = controls.apply(event, player, self.terrain)
                if command:
                    reason = self._engine.issue(seat, command)
                    controls.acknowledge(player, command, reason)
                    results.append(
                        Result(
                            seat,
                            index,
                            reason,
                            command["type"],
                            controls.cursor,
                            command.get("target", command.get("unit")),
                            command.get("ability"),
                        )
                    )
            if controls.panning:
                controls.pan(player, self.terrain.size)
        return tuple(results)
