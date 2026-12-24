"""Common palette and circular ground markers."""

from math import cos, sin, tau

from .camera import Point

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
