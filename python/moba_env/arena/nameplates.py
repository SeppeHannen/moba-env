"""Screen-space health labels shared by rendering, picking and training."""

from __future__ import annotations

from typing import TYPE_CHECKING, NamedTuple

from .camera import Point
from .layout import Box, Layout

if TYPE_CHECKING:
    from .view import Entity, View


class Plate(NamedTuple):
    """Extents relative to the center of the health strip, including name and timers."""

    radius: int
    above: int
    below: int

    def bounds(self, center: Point) -> Box:
        """Return the full reserved rectangle at this bar center."""
        x, y = center
        return (
            round(x) - self.radius,
            round(y) - self.above,
            2 * self.radius,
            self.above + self.below,
        )


def plate(unit: Entity, scale: float) -> Plate:
    """Reserve enough pixels even where the HUD font and bar height hit their minima."""
    radius = round(unit.bar_width * scale / 2) + 1
    if unit.kind == "champion":
        return Plate(max(20, radius), max(10, round(21 * scale)), max(5, round(11 * scale)))
    return Plate(radius, max(3, round(5 * scale)), max(5, round(7 * scale)))


def health_strip(unit: Entity, center: Point, scale: float) -> Box:
    """Share the exact painted health rectangle with the pointer."""
    width = round(unit.bar_width * scale)
    reference_height = {"champion": 9, "minion": 4}.get(unit.kind, 7)
    height = max(4, round(reference_height * scale))
    return round(center[0]) - width // 2, round(center[1]) - height // 2, width, height


def paint_order(view: View) -> tuple[Entity, ...]:
    """Draw back to front, breaking ties within a layer by depth and identity."""

    def layer(unit: Entity) -> int:
        """Show enemy minions over allies, with enemy champions and the player on top."""
        if unit.identity == view.player.champion.identity:
            return 5
        friendly = unit.team == view.player.team
        if unit.kind == "champion":
            return 1 if friendly else 4
        if unit.kind == "minion":
            return 2 if friendly else 3
        return 0

    camera = view.camera
    units = (
        u
        for u in view.player.entities
        if u.health > 0 and camera.display.contains(camera.project(u.position))
    )
    return tuple(sorted(units, key=lambda u: (layer(u), -u.position[1], u.identity)))


def bar_center(view: View, unit: Entity) -> Point:
    """Align horizontally with the ground hitbox and vertically with the lifted head."""
    x, _ = view.camera.project(unit.position)
    height = 4.1 if unit.kind in ("tower", "core_tower") else 3.35
    _, y = view.camera.project(unit.position, unit.lift + unit.size * height)
    return round(x), round(y) - plate(unit, Layout(view.camera.display).scale).below


def overlaps(first: Box, second: Box) -> bool:
    """Test two half-open pixel rectangles for shared pixels."""
    x, y, w, h = first
    left, top, width, height = second
    return x < left + width and left < x + w and y < top + height and top < y + h


def readable_bars(view: View, positions: dict[int, Point], overlay: Box | None) -> set[int]:
    """Only the HUD and foreground health strips can cover a health strip."""
    if view.shopping or "tab" in view.held:
        return set()
    display = view.camera.display
    scale = Layout(display).scale
    covered = list(view.panels)
    if overlay:
        covered.append(overlay)
    readable = set()
    for unit in reversed(view.bar_units):
        center = positions[unit.identity]
        strip = health_strip(unit, center, scale)
        x, y, width, height = strip
        fits = x >= 0 and y >= 0 and x + width <= display.width and y + height <= display.height
        if fits and not any(overlaps(strip, box) for box in covered):
            readable.add(unit.identity)
        covered.append(strip)
    return readable
