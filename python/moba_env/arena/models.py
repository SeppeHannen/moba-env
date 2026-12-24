"""Low-poly models built from shaded rings in three-dimensional world space."""

from math import cos, sin, tau

from pygame import Surface, draw

from .camera import Camera, Point
from .view import Entity

Color = tuple[int, int, int]
TEAMS: dict[str | None, Color] = {
    "blue": (51, 189, 251),
    "red": (249, 87, 98),
    None: (234, 171, 69),
}
GOLD = (240, 193, 111)
STONE = (123, 145, 151)
DARK = (40, 54, 76)
IVORY = (234, 235, 216)
CLOAKS: dict[str, Color] = {
    "gravel": (184, 122, 67),
    "quill": (45, 133, 117),
    "thorn": (119, 158, 73),
    "vesper": (139, 91, 204),
    "mender": (218, 212, 169),
}


def shade(color: Color, factor: float) -> Color:
    """Scale a material by the directional light."""
    r, g, b = color
    return min(255, int(r * factor)), min(255, int(g * factor)), min(255, int(b * factor))


def ring(position: Point, radius: float, sides: int = 8, angle: float = 0.0) -> list[Point]:
    """Build a horizontal polygon around the model origin."""
    x, y = position
    return [
        (x + radius * cos(angle + i * tau / sides), y + radius * sin(angle + i * tau / sides))
        for i in range(sides)
    ]


class Mesh:
    def __init__(
        self,
        image: Surface,
        camera: Camera,
        position: Point,
        scale: float,
        lift: float,
        light: float,
    ) -> None:
        """Place one local coordinate system in the scene."""
        self.image = image
        self.camera = camera
        self.origin = position
        self.size = scale
        self.lift = lift
        self.light = light

    def segment(
        self,
        base: float,
        top: float,
        lower: float,
        upper: float,
        color: Color,
        x: float = 0.0,
        y: float = 0.0,
        sides: int = 6,
        angle: float = 0.0,
    ) -> None:
        """Project a tapered solid and draw its camera-facing facets."""
        center = (self.origin[0] + x * self.size, self.origin[1] + y * self.size)
        low = [
            self.camera.project(p, self.lift + base * self.size)
            for p in ring(center, lower * self.size, sides, angle)
        ]
        high = [
            self.camera.project(p, self.lift + top * self.size)
            for p in ring(center, upper * self.size, sides, angle)
        ]
        for index in range(sides):
            a, b, c, d = low[index - 1], low[index], high[index], high[index - 1]
            if (b[0] - a[0]) * (d[1] - a[1]) < (b[1] - a[1]) * (d[0] - a[0]):
                direction = angle + (index - 0.5) * tau / sides
                brightness = 0.68 - 0.28 * cos(direction) - 0.13 * sin(direction)
                draw.polygon(self.image, shade(color, brightness * self.light), [a, b, c, d])
        if upper:
            draw.polygon(self.image, shade(color, self.light * 1.13), high)

    def hero(self, unit: Entity, time: float) -> None:
        """Assemble a helmet, shoulder plates, cloak, boots and characteristic weapon."""
        team = TEAMS[unit.team]
        cloak = CLOAKS[unit.name]
        bob = 0.24 if unit.winding_up else 0.085 * sin(time * 4)
        if unit.dashing:
            bob = -0.19
        for side in (-1, 1):
            self.segment(
                0, 0.52, 0.25, 0.19, DARK, 0.32 * side, -0.13 + side * 0.17 * sin(time * 9)
            )
        self.segment(0.27, 1.18 + bob, 0.78, 0.46, cloak)
        self.segment(0.69, 0.8, 0.65, 0.63, GOLD)
        self.segment(0.84, 1.4 + bob, 0.47, 0.69, team)
        for side in (-1, 1):
            self.segment(0.95, 1.36 + bob, 0.29, 0.39, DARK, side * 0.67)
            self.segment(
                1.33 + bob, 1.55 + bob, 0.44, 0.28, GOLD if unit.winding_up else team, side * 0.67
            )
        self.segment(1.4 + bob, 1.98 + bob, 0.3, 0.45, IVORY, 0, -0.17)
        self.segment(1.65 + bob, 1.83 + bob, 0.43, 0.45, DARK, 0, -0.2)
        self.segment(1.96 + bob, 2.18 + bob, 0.49, 0.28, cloak, 0, -0.17)
        if unit.name == "gravel":
            self.segment(0.5, 1.55, 0.09, 0.09, GOLD, 0.97, -0.44)
            self.segment(1.43, 2.13, 0.53, 0.45, STONE, 0.97, -0.44, 4)
            self.segment(1.75, 1.88, 0.53, 0.53, GOLD, 0.97, -0.44, 4)
        elif unit.name == "quill":
            for side in (-1, 1):
                self.segment(0.68, 1.75, 0.09, 0.015, IVORY, side * 0.87, -0.4, 4)
        else:
            self.segment(0.03, 2.1, 0.07, 0.07, GOLD, 0.97, -0.3)
            self.segment(1.88, 2.54 + bob, 0.35, 0, team, 0.97, -0.3, 5)
            if unit.name == "thorn":
                for side in (-1, 1):
                    self.segment(1.99, 2.56, 0.19, 0, IVORY, side * 0.36)

    def building(self, unit: Entity, time: float) -> None:
        """Stack masonry, metal bands and a floating team crystal."""
        team = TEAMS[unit.team]
        self.segment(0, 0.38, 1.27, 1.15, DARK, sides=8)
        self.segment(0.38, 0.57, 1.15, 0.94, STONE, sides=8)
        tower = unit.kind in ("tower", "core_tower")
        height = 2.2 if tower else 0.8
        self.segment(0.57, height, 0.88, 0.62, STONE, sides=8)
        self.segment(height, height + 0.26, 1.0, 1.0, GOLD, sides=8)
        self.segment(height + 0.26, height + 0.42, 0.97, 0.85, DARK, sides=8)
        radius = 0.89 if unit.kind == "core" else 0.53
        z = height + 1 + 0.12 * sin(time * 3)
        self.segment(height + 0.4, z, 0.07, radius, team, angle=time)
        self.segment(z, z + 1.4 * radius, radius, 0.0, team, angle=time)

    def draw_unit(self, unit: Entity, time: float) -> None:
        """Choose the mesh by the engine's entity type."""
        if unit.kind == "champion":
            self.hero(unit, time)
        elif unit.kind in ("minion", "monster", "ward"):
            self.segment(0, 1.12, 0.86, 0.54, TEAMS[unit.team])
            self.segment(1.0, 1.62, 0.49, 0.65, IVORY)
            peak = 2.6 if unit.name == "caster" else 1.94
            self.segment(1.58, peak + 0.13 * sin(time * 5), 0.79, 0.16, TEAMS[unit.team])
            if unit.name in ("siege", "melee"):
                self.segment(0.64, 1.42, 0.51, 0.51, GOLD, -0.56, -0.21, 4)
        else:
            self.building(unit, time)
