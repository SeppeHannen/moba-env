"""Map-anchored team sight for the terrain and scenery of one player frame."""

from collections.abc import Callable
from dataclasses import dataclass
from math import ceil, floor

from .camera import Camera, Point

SPACING = 64
# Include the blur neighbourhood and the roots of scenery protruding into view.
MARGIN = 6


@dataclass(frozen=True)
class Fog:
    """A detached patch of the map grid, sampled from low to high world Y."""

    origin: Point
    size: tuple[int, int]
    visible: list[bool]

    def transform(self) -> tuple[float, float, float, float]:
        """Map world coordinates to the centers of the corresponding texture cells."""
        width, height = self.size
        x, y = self.origin
        return (
            1 / (width * SPACING),
            1 / (height * SPACING),
            (0.5 - x / SPACING) / width,
            (0.5 - y / SPACING) / height,
        )

    def texture(self) -> bytes:
        """Soften sight spatially with a five-tap binomial filter along each axis."""
        import numpy as np

        width, height = self.size
        samples: np.typing.NDArray[np.float64] = np.asarray(self.visible, dtype=np.float64).reshape(
            height, width
        )
        # Transposing after each pass filters both axes and restores the original layout.
        for _ in range(2):
            rows = np.pad(samples, ((2, 2), (0, 0)), mode="edge")
            samples = (
                rows[:-4] + 4 * rows[1:-3] + 6 * rows[2:-2] + 4 * rows[3:-1] + rows[4:]
            ).T / 16
        return np.rint(samples * 255).astype(np.uint8).tobytes()


def sample_fog(camera: Camera, sight: Callable[[list[Point]], list[bool]]) -> Fog:
    """Cover the perspective footprint without moving sample points when the camera pans."""
    width, height = camera.display.size
    left, top = camera.ground((0, 0))
    right, _ = camera.ground((width, 0))
    _, bottom = camera.ground((0, height))
    x = (floor(left / SPACING) - MARGIN) * SPACING
    y = (floor(bottom / SPACING) - MARGIN) * SPACING
    columns = ceil((right - left) / SPACING) + 2 * MARGIN + 1
    rows = ceil((top - bottom) / SPACING) + 2 * MARGIN + 1
    points: list[Point] = [
        (east, north)
        for north in range(y, y + rows * SPACING, SPACING)
        for east in range(x, x + columns * SPACING, SPACING)
    ]
    return Fog((x, y), (columns, rows), sight(points))
