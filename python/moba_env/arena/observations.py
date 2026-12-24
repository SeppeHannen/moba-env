"""One frame contract shared by training, inspection and recorded play."""

from dataclasses import dataclass
from enum import Enum
from pathlib import Path

import msgspec

from .match import Match, Settings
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


def sample(match: Match, seat: int, mode: Mode) -> Observation:
    """Select the requested modalities at the current decision boundary."""
    screen = match.settings.display
    image = None if mode == Mode.VECTOR else Pixels(*screen.size, match.pixels(seat))
    return Observation(seat, match.tick, image, None if mode == Mode.PIXELS else match.view(seat))


def labels(view: View) -> Labels:
    """Provide separate supervised targets with masks for unobservable values."""
    targets = []
    bars = view.bar_positions()
    for unit in view.player.entities:
        x, y = view.camera.project(unit.position)
        visible = view.on_screen(unit)
        bar = bars.get(unit.identity)
        health_visible = bar is not None and view.scene_pixel(bar)
        targets.append(Target(unit.identity, x, y, unit.fraction, visible, health_visible, bar))
    cooldowns = tuple(
        Cooldown(a.slot, a.cooldown, not view.shopping and a.rank > 0)
        for a in view.player.abilities
    )
    return Labels(view.player.seat, view.player.tick, tuple(targets), cooldowns)


def inspect(match: Match, seat: int, directory: Path) -> None:
    """Save a lossless player PNG and matching typed data outside the policy."""
    import pygame

    view = match.view(seat)
    data = Capture(match.settings, view, labels(view))
    directory.mkdir(parents=True, exist_ok=True)
    name = directory / f"seat-{seat}-tick-{match.tick}"
    name.with_suffix(".json").write_bytes(msgspec.json.format(msgspec.json.encode(data)))
    image = pygame.image.frombytes(match.pixels(seat), view.camera.display.size, "RGB")
    pygame.image.save(image, str(name.with_suffix(".png")))
