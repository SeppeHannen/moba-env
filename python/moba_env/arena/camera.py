"""One perspective transform for pixels, labels and pointer picking."""

from dataclasses import dataclass
from math import hypot

from msgspec import Struct

Point = tuple[float, float]


class Display(Struct, frozen=True, forbid_unknown_fields=True):
    width: int = 960
    height: int = 540

    def __post_init__(self) -> None:
        """Reject resolutions that cannot fit the controls."""
        if not (
            180 <= self.height <= 2160 and self.height * 1.3 <= self.width <= self.height * 2.5
        ):
            raise ValueError("Expected 180–2160 pixels high and aspect ratio 1.3–2.5")

    @property
    def size(self) -> tuple[int, int]:
        """Return the RGB surface dimensions."""
        return self.width, self.height

    def contains(self, point: Point) -> bool:
        """Test the half-open pixel bounds."""
        x, y = point
        return 0 <= x < self.width and 0 <= y < self.height

    @property
    def minimap_side(self) -> float:
        """Share the exact inset size across placement, drawing and picking."""
        return self.height * 0.265

    def minimap(self, point: Point, size: float) -> Point:
        """Map a ground point onto the square inset."""
        side = self.minimap_side
        return self.width - side * (1 - point[0] / size), self.height - side * point[1] / size

    def map_click(self, point: Point, size: float) -> Point | None:
        """Return a minimap click's destination when inside the inset."""
        side = self.minimap_side
        x, y = (self.width - point[0]) / side, (self.height - point[1]) / side
        return ((1 - x) * size, y * size) if x <= 1 and y <= 1 else None


@dataclass(frozen=True)
class Camera:
    display: Display
    center: Point
    zoom: float = 1.0

    def scale(self, y: float, height: float = 0.0) -> float:
        """Return focal length divided by camera depth, in pixels per game unit."""
        depth = 3000 / self.zoom + 0.6 * (y - self.center[1]) - 0.8 * height
        return self.display.height * 1.38 / max(1000.0 / self.zoom, depth)

    def project(self, point: Point, height: float = 0.0) -> Point:
        """Project a vertex from the ground plane plus vertical offset."""
        x, y = point
        scale = self.scale(y, height)
        return (
            self.display.width / 2 + (x - self.center[0]) * scale,
            self.display.height / 2 - (0.8 * (y - self.center[1]) + 0.6 * height) * scale,
        )

    def ground(self, pixel: Point) -> Point:
        """Intersect the screen ray with the flat playable plane."""
        offset = self.display.height / 2 - pixel[1]
        y = self.center[1] + offset * 3000 / self.zoom / (
            0.8 * self.display.height * 1.38 - 0.6 * offset
        )
        return self.center[0] + (pixel[0] - self.display.width / 2) / self.scale(y), y

    def pick_distance(self, point: Point, lift: float, cursor: Point) -> float:
        """Measure distance to the projected foot-to-body segment, including lift."""
        x, y = self.project(point)
        head = self.project(point, lift)
        dx, dy = head[0] - x, head[1] - y
        fraction = ((cursor[0] - x) * dx + (cursor[1] - y) * dy) / max(1.0, dx * dx + dy * dy)
        fraction = max(0.0, min(1.0, fraction))
        return hypot(cursor[0] - x - dx * fraction, cursor[1] - y - dy * fraction)

    def projection(self) -> tuple[float, ...]:
        """Return a row-major clip matrix, positive screen Y down for RGB readback."""
        x, y = self.center
        focal = 2 * 1.38
        horizontal = focal * self.display.height / self.display.width
        depth = 3000 / self.zoom - 0.6 * y
        return (
            horizontal,
            0.0,
            0.0,
            -x * horizontal,
            0.0,
            -0.8 * focal,
            -0.6 * focal,
            0.8 * focal * y,
            0.0,
            0.6,
            -0.8,
            depth - 1200,
            0.0,
            0.6,
            -0.8,
            depth,
        )
