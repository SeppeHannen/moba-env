"""Oriented projectile art, anchored to the current visible position and heading."""

from dataclasses import dataclass
from math import dist

import pygame

from .camera import Point
from .models import GOLD, IVORY, Color, shade
from .spells import SPELLS
from .view import Effect, Entity, View


@dataclass(frozen=True)
class Flight:
    """Measure the wake backwards from the head, in projected radius units."""

    head: Point
    forward: Point
    radius: float
    length: float

    def point(self, behind: float, across: float = 0) -> Point:
        """Rotate local detail into screen space, clipping the trail at launch."""
        x, y = self.head
        dx, dy = self.forward
        along = min(behind, self.length)
        return x - self.radius * (dx * along + dy * across), y + self.radius * (
            dx * across - dy * along
        )


def project(view: View, effect: Effect, owner: Entity | None) -> Flight:
    """Use the ground projection for direction without extrapolating future positions."""
    camera = view.camera
    head = camera.project(effect.position, 72)
    x, y = effect.position
    dx, dy = effect.direction
    back = camera.project((x - dx * 80, y - dy * 80), 72)
    distance = dist(head, back)
    direction = (
        ((head[0] - back[0]) / distance, (head[1] - back[1]) / distance) if distance else (0.0, 0.0)
    )
    large = owner and (owner.name == "siege" or owner.kind in ("champion", "tower", "core_tower"))
    radius = max(
        (5.5 if large else 3.7) * camera.display.height / 540, effect.radius * camera.scale(y)
    )
    length = 5.6 if large else 4.3
    if owner:
        origin = camera.project(owner.position, owner.lift + owner.size * 1.5)
        length = min(length, dist(origin, head) / radius)
    return Flight(head, direction, radius, length)


def draw_shot(
    image: pygame.Surface, flight: Flight, effect: Effect, owner: Entity | None, color: Color
) -> None:
    """Keep the team border around a distinct arrow, magic bolt or siege round."""
    point = flight.point
    style = SPELLS[effect.spell] if effect.spell else None
    pigment = style.tint if style else color
    motif = style.motif if style else owner.name if owner else ""
    if not style and motif in ("mender", "vesper", "quill"):
        pigment = {"mender": (108, 255, 194), "vesper": (219, 156, 255), "quill": GOLD}[motif]
    for tint, width in ((shade(color, 0.24), 1.05), (color, 0.83), (pigment, 0.57), (IVORY, 0.25)):
        if flight.forward != (0.0, 0.0):
            points = [point(flight.length), point(0, width), point(-width), point(0, -width)]
            pygame.draw.polygon(image, tint, points)
            pygame.draw.aalines(image, tint, True, points)
        if motif not in ("arrow", "quill"):
            pygame.draw.aacircle(image, tint, flight.head, max(1, flight.radius * width))

    if flight.forward == (0.0, 0.0):
        return
    if motif in ("arrow", "quill"):
        for side in (-1, 1):
            pygame.draw.aalines(
                image,
                IVORY,
                False,
                [point(-0.88), point(1.05, side * 0.86), point(0.58, side * 0.12)],
            )
            pygame.draw.aaline(image, pigment, point(2.6), point(3.6, side * 0.54))
    elif motif == "bolt":
        for side in (-1, 1):
            pygame.draw.aalines(
                image,
                IVORY,
                False,
                [point(0), point(1.7, side * 1.1), point(1.4, side * 0.43), point(4, side * 0.94)],
            )
    elif motif == "chains":
        for step in (1, 2, 3):
            pygame.draw.aalines(
                image,
                IVORY,
                True,
                [point(step - 0.58), point(step, 0.52), point(step + 0.58), point(step, -0.52)],
            )
    elif motif in ("vesper", "mender"):
        for side in (-1, 1):
            pygame.draw.aalines(
                image,
                pigment,
                False,
                [point(0, side * 0.52), point(1.2, side * 1.05), point(3.8, side * 0.33)],
            )
    elif owner and (owner.name == "siege" or owner.kind in ("tower", "core_tower")):
        pygame.draw.aacircle(image, IVORY, flight.head, flight.radius * 1.32, 1)
