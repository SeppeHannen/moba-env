"""One frame contract shared by training, inspection and recorded play."""

from collections.abc import Callable
from dataclasses import dataclass
from enum import Enum
from pathlib import Path

import msgspec

from .layout import contains
from .match import PRESENTATION, Match, Settings
from .tooltips import hovered_ability, spell_bounds
from .view import View


class Mode(str, Enum):
    VECTOR = "vector"
    PIXELS = "pixels"
    PAIRED = "paired"


@dataclass(frozen=True)
class Pixels:
    width: int
    height: int
    rgb: bytes


@dataclass(frozen=True)
class Observation:
    seat: int
    tick: int
    pixels: Pixels | None
    vector: View | None


@dataclass(frozen=True)
class Target:
    identity: int
    x: float
    y: float
    health: float
    position_visible: bool
    health_visible: bool
    bar: tuple[float, float] | None


@dataclass(frozen=True)
class Cooldown:
    slot: str
    seconds: float
    visible: bool


@dataclass(frozen=True)
class Labels:
    seat: int
    tick: int
    units: tuple[Target, ...]
    cooldowns: tuple[Cooldown, ...]


@dataclass(frozen=True)
class Capture:
    """Structured sidecar for one player PNG, with supervision kept separate."""

    settings: Settings
    view: View
    labels: Labels
    presentation: str = PRESENTATION


def sample(match: Match, seat: int, mode: Mode) -> Observation:
    """Select the requested modalities at the current decision boundary."""
    return prepare(match, seat, mode)()


def prepare(match: Match, seat: int, mode: Mode) -> Callable[[], Observation]:
    """Freeze a boundary now, deferring graphics to the calling thread."""
    screen = match.settings.display
    tick = match.tick
    draw = None if mode == Mode.VECTOR else match.defer_pixels(seat)
    vector = None if mode == Mode.PIXELS else match.view(seat)

    def finish() -> Observation:
        """Read a single detached frame, independent of subsequent simulation."""
        image = Pixels(*screen.size, draw()) if draw else None
        return Observation(seat, tick, image, vector)

    return finish


def labels(view: View) -> Labels:
    """Provide separate supervised targets with masks for unobservable values."""
    targets = []
    bars = view.bar_positions()
    card = hovered_ability(view)
    overlay = spell_bounds(view, card) if card else None
    for unit in view.player.entities:
        x, y = view.camera.project(unit.position)
        visible = view.on_screen(unit) and (overlay is None or not contains(overlay, (x, y)))
        bar = bars.get(unit.identity)
        health_visible = (
            bar is not None
            and view.scene_pixel(bar)
            and (overlay is None or not contains(overlay, bar))
        )
        targets.append(Target(unit.identity, x, y, unit.fraction, visible, health_visible, bar))
    cooldowns = tuple(
        Cooldown(a.slot, a.cooldown, not view.shopping and "tab" not in view.held and a.rank > 0)
        for a in view.player.abilities
    )
    return Labels(view.player.seat, view.player.tick, tuple(targets), cooldowns)


def inspect(match: Match, seat: int, directory: Path) -> None:
    """Save a lossless player PNG and matching typed data outside the policy."""
    save(match.settings, match.view(seat), match.pixels(seat), directory)


def save(settings: Settings, view: View, rgb: bytes, directory: Path) -> None:
    """Write a detached boundary frame without needing a running match."""
    import pygame

    data = Capture(settings, view, labels(view))
    directory.mkdir(parents=True, exist_ok=True)
    name = directory / f"seat-{view.player.seat}-tick-{view.player.tick}"
    name.with_suffix(".json").write_bytes(msgspec.json.format(msgspec.json.encode(data)))
    image = pygame.image.frombytes(rgb, view.camera.display.size, "RGB")
    pygame.image.save(image, str(name.with_suffix(".png")))
