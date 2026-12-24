"""Static map geometry, independent cosmetic variation and team fog."""

import itertools
from math import dist, sin
from random import Random

from pygame import Surface, draw, transform

from .camera import Camera, Point
from .models import TEAMS, Color, Mesh, ring, shade
from .view import Map


def path(
    image: Surface,
    camera: Camera,
    line: tuple[Point, ...],
    radius: float,
    color: tuple[int, int, int],
) -> None:
    """Project a ground ribbon with a constant world width."""
    for start, end in itertools.pairwise(line):
        factor = radius / dist(start, end)
        dx, dy = (end[1] - start[1]) * factor, (start[0] - end[0]) * factor
        a, b = start
        c, d = end
        vertices = [(a + dx, b + dy), (a - dx, b - dy), (c - dx, d - dy), (c + dx, d + dy)]
        # Clip before projection so long paths crossing the near plane stay straight.
        near = camera.ground((0.0, camera.display.height + 1.0))[1]
        clipped = []
        for index, (x, y) in enumerate(vertices):
            px, py = vertices[index - 1]
            if (py < near) != (y < near):
                clipped.append((px + (x - px) * (near - py) / (y - py), near))
            if y >= near:
                clipped.append((x, y))
        if len(clipped) >= 3:
            draw.polygon(image, color, [camera.project(p) for p in clipped])
    for p in line:
        draw.polygon(image, color, [camera.project(q) for q in ring(p, radius, 12)])


def paving(line: tuple[Point, ...], random: Random) -> list[tuple[Point, list[Point], Color]]:
    """Construct small bevelled lane stones in a local tangent frame."""
    stones = []
    for start, end in itertools.pairwise(line):
        length = dist(start, end)
        dx, dy = (end[0] - start[0]) / length, (end[1] - start[1]) / length
        for row in range(-2, 3):
            for step in range(68 + 65 * (row % 2), int(length), 134):
                x = start[0] + step * dx - row * 94 * dy
                y = start[1] + step * dy + row * 94 * dx
                outline = [
                    (x + u * dx - v * dy, y + u * dy + v * dx)
                    for u, v in ((-63, -43), (50, -43), (63, -31), (63, 43), (-52, 43), (-63, 32))
                ]
                stones.append(((x, y), outline, shade((177, 169, 143), random.uniform(0.93, 1.08))))
    return stones


class Landscape:
    def __init__(self, terrain: Map, seed: int) -> None:
        """Generate material tints and fixed decorative geometry once."""
        self.terrain = terrain
        random = Random(seed)
        self.light = random.uniform(0.91, 1.1)
        self.grass = (random.randrange(53, 76), random.randrange(112, 132), 95)
        self.trees = [(point, random.uniform(64, 115)) for wall in terrain.walls for point in wall]
        self.details = [
            (
                (random.uniform(0, terrain.size), random.uniform(0, terrain.size)),
                random.randrange(9, 43),
            )
            for _ in range(4800)
        ]

        self.paving = [tile for line in terrain.lanes.values() for tile in paving(line, random)]
        self.ripples = [
            (x, terrain.size - x + random.uniform(-285, 285), random.uniform(22, 120))
            for x in range(840, 11200, 16)
        ]

    def ground(self, image: Surface, camera: Camera, time: float) -> None:
        """Compose the navigable surface and raised terrain."""
        self.grassland(image, camera)
        self.roads(image, camera)
        self.water(image, camera, time)
        self.fortresses(image, camera)
        self.forest(image, camera)

    def grassland(self, image: Surface, camera: Camera) -> None:
        """Cover the playable square with mottled grass."""
        size = self.terrain.size
        image.fill((20, 44, 55))
        draw.polygon(
            image,
            self.grass,
            [camera.project(p) for p in ((0, 0), (size, 0), (size, size), (0, size))],
        )
        for point, length in self.details:
            if abs(point[0] - camera.center[0]) < 4000 and abs(point[1] - camera.center[1]) < 2700:
                x, y = point
                draw.line(
                    image,
                    shade(self.grass, 1.18),
                    camera.project(point),
                    camera.project((x + length, y + length * 0.4)),
                    2,
                )

    def roads(self, image: Surface, camera: Camera) -> None:
        """Lay staggered flagstones along the lane centerlines."""
        for line in self.terrain.lanes.values():
            path(image, camera, line, 361, (92, 126, 91))
            path(image, camera, line, 280, (163, 156, 120))
            path(image, camera, line, 240, (146, 143, 119))
        for center, vertices, color in self.paving:
            if (
                abs(center[0] - camera.center[0]) < 4300
                and abs(center[1] - camera.center[1]) < 2700
            ):
                draw.polygon(image, color, [camera.project(p) for p in vertices])

    def water(self, image: Surface, camera: Camera, time: float) -> None:
        """Animate highlights along the shallow river."""
        size = self.terrain.size
        river = ((700.0, size - 700), (size - 700, 700.0))
        for width, color in ((350, (98, 161, 142)), (298, (67, 148, 151)), (234, (48, 130, 148))):
            path(image, camera, river, width, color)
        for x, y, length in self.ripples:
            if camera.display.contains(camera.project((x, y))):
                offset = 18 * sin(time * 1.6 + x)
                draw.line(
                    image,
                    (86, 164, 169),
                    camera.project((x + offset, y)),
                    camera.project((x + offset + length, y + 7)),
                    1,
                )

    def fortresses(self, image: Surface, camera: Camera) -> None:
        """Mark both fountains and their stone courtyards."""
        for team, center in self.terrain.fountains.items():
            for radius, color in (
                (1960, (73, 105, 107)),
                (1910, (106, 130, 125)),
                (1480, (130, 149, 140)),
                (590, TEAMS[team]),
                (550, (72, 105, 124)),
                (300, (109, 146, 153)),
            ):
                draw.polygon(image, color, [camera.project(p) for p in ring(center, radius, 16)])
            for vertex in ring(center, 1900, 16):
                draw.line(image, (82, 112, 113), camera.project(center), camera.project(vertex), 2)

    def forest(self, image: Surface, camera: Camera) -> None:
        """Raise the wall silhouettes and distinguish brush from solid terrain."""
        for wall in self.terrain.walls:
            for z, color in ((0, (39, 63, 69)), (65, (64, 94, 93)), (100, (61, 106, 82))):
                draw.polygon(image, color, [camera.project(p, z) for p in wall])
        for point, scale in self.trees:
            if camera.display.contains(camera.project(point)):
                tree = Mesh(image, camera, point, scale, 50, self.light)
                tree.segment(0, 1.6, 1.0, 0.17, (32, 84, 71))
                tree.segment(0.76, 2.19, 0.76, 0, (48, 115, 81))
        for bush in self.terrain.bushes:
            draw.polygon(image, (53, 96, 59), [camera.project(p) for p in bush])
            for point in bush:
                if camera.display.contains(camera.project(point)):
                    Mesh(image, camera, point, 50.0, 0.0, self.light).segment(
                        0, 2, 1.2, 0, (139, 172, 73)
                    )


def fog_points(camera: Camera) -> list[Point]:
    """Sample pixel centers on a 48 by 27 team-visibility grid."""
    width, height = camera.display.size
    return [
        camera.ground(((x + 0.5) * width / 48, (y + 0.5) * height / 27))
        for y in range(27)
        for x in range(48)
    ]


def fog(image: Surface, visible: list[bool]) -> None:
    """Soften only the terrain mask. Entities are culled by the engine."""
    from pygame import SRCALPHA

    overlay = Surface((48, 27), SRCALPHA)
    for index, seen in enumerate(visible):
        if not seen:
            overlay.set_at((index % 48, index // 48), (8, 18, 42, 156))
    image.blit(transform.smoothscale(overlay, image.get_size()), (0, 0))
