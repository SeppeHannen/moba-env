"""Screen-space health labels shared by rendering, picking and training."""

from __future__ import annotations

from typing import TYPE_CHECKING, NamedTuple

from .camera import Camera, Point
from .layout import Box, Layout, contains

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
    height = max(4, round((9 if unit.kind == "champion" else 7) * scale))
    return round(center[0]) - width // 2, round(center[1]) - height // 2, width, height


def body_bounds(camera: Camera, unit: Entity) -> Box:
    """Protect the projected head and torso, including airborne displacement."""
    foot_x, foot_y = camera.project(unit.position, unit.lift)
    head_x, head_y = camera.project(unit.position, unit.lift + unit.size * 3.1)
    radius = unit.size * camera.scale(unit.position[1], unit.lift) * 0.86
    left = round(min(foot_x, head_x) - radius)
    right = round(max(foot_x, head_x) + radius)
    return left, round(head_y), right - left, round(foot_y + radius * 0.3) - round(head_y)


def nearest_center(
    preferred: Point, shape: Plate, occupied: list[Box], screen: tuple[int, int]
) -> Point:
    """Find the nearest free center, favoring a short rise over covering a unit below.

    A closest legal position is either aligned with the anchor or flush against
    an obstacle. Scan those columns in distance order and skip unreachable ones.
    """
    width, height = screen
    px, py = preferred
    left, right = shape.radius, width - shape.radius
    top, bottom = shape.above, height - shape.below
    x = min(right, max(left, round(px)))
    y = min(bottom, max(top, round(py)))
    if all(
        x + shape.radius <= bx
        or x - shape.radius >= bx + w
        or y + shape.below <= by
        or y - shape.above >= by + h
        for bx, by, w, h in occupied
    ):
        return x, y
    columns = {x, left, right}
    forbidden = []
    for bx, by, w, h in occupied:
        start, end = bx - shape.radius, bx + w + shape.radius
        forbidden.append((start, end, by - shape.below, by + h + shape.above))
        if left <= start <= right:
            columns.add(start)
        if left <= end <= right:
            columns.add(end)
    best = None
    distance = float("inf")
    for cx in sorted(columns, key=lambda value: (abs(value - x), value)):
        lateral = 1.4 * (cx - x) ** 2
        if lateral >= distance:
            break
        intervals = sorted((a, b) for lo, hi, a, b in forbidden if lo < cx < hi)
        up = down = y
        for a, b in intervals:
            if a < down < b:
                down = b
        for a, b in reversed(intervals):
            if a < up < b:
                up = a
        for cy in (up, down):
            cost = lateral + (cy - y) ** 2 * (2 if cy > y else 1)
            if top <= cy <= bottom and cost < distance:
                best = (cx, cy)
                distance = cost
    # Fully saturated displays must still have a bounded anchor.
    return best if best is not None else (x, y)


def arrange(view: View) -> dict[int, Point]:
    """Place champions first and keep all bars clear of visible bodies and HUD panels."""
    camera = view.camera
    layout = Layout(camera.display)
    units = [
        u
        for u in view.player.entities
        if u.health > 0 and camera.display.contains(camera.project(u.position))
    ]
    panels = view.panels
    occupied = list(panels)
    occupied.extend(
        body_bounds(camera, u) for u in units if u.kind in ("champion", "minion", "monster")
    )
    positions = {}
    for unit in sorted(units, key=lambda u: (u.kind != "champion", -u.position[1], u.identity)):
        shape = plate(unit, layout.scale)
        x, y = view.bar_anchor(unit)
        foot = camera.project(unit.position)
        if any(contains(panel, foot) and contains(panel, (x, max(0, y))) for panel in panels):
            continue
        preferred = (x, y - shape.below)
        center = nearest_center(preferred, shape, occupied, camera.display.size)
        occupied.append(shape.bounds(center))
        positions[unit.identity] = center
    return positions
