"""Paint the public map once and plant scenery inside its collision and brush outlines."""

from dataclasses import dataclass
from itertools import pairwise
from math import cos, dist, sin, tau
from random import Random

import pygame

from .camera import Camera, Point
from .models import TEAMS, Color, shade
from .view import Map

SIDE = 4096


@dataclass(frozen=True)
class Prop:
    model: str
    position: Point
    scale: float
    yaw: float
    team: str | None = None


def fog_points(camera: Camera) -> list[Point]:
    """Sample pixel centers on a 48 by 27 team-visibility grid."""
    width, height = camera.display.size
    return [
        camera.ground(((x + 0.5) * width / 48, (y + 0.5) * height / 27))
        for y in range(27)
        for x in range(48)
    ]


def inside(p: Point, outline: tuple[Point, ...]) -> bool:
    """Use crossing parity so concave jungle walls keep their entrances."""
    x, y = p
    return (
        sum(
            (a[1] > y) != (b[1] > y) and x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0]
            for a, b in pairwise((*outline, outline[0]))
        )
        % 2
        == 1
    )


class Basin:
    """Bake world-space color, contact shadows and static placements from the map."""

    def __init__(self, terrain: Map, seed: int) -> None:
        """Generate a stable atlas without reading any match state."""
        self.terrain = terrain
        self.factor = SIDE / terrain.size
        # A packed RGB row is four-byte aligned at this width. Upload it directly.
        self.surface = pygame.image.frombuffer(bytearray(SIDE * SIDE * 3), (SIDE, SIDE), "RGB")
        self.random = Random(seed)
        self.props: list[Prop] = []
        self.meadows()
        self.river()
        for lane in terrain.lanes.values():
            self.lane(lane)
        self.courts()
        for wall in terrain.walls:
            self.grove(wall, False)
        for bush in terrain.bushes:
            self.grove(bush, True)

        self.coast()

    def coast(self) -> None:
        """Scatter offshore rocks beyond the boundary without closing any routes."""
        random = self.random
        size = round(self.terrain.size)
        for along in range(-400, size + 400, 190):
            for shore in (0, size):
                edge = shore + (1 if shore else -1) * random.uniform(240, 560)
                for point in ((edge, along), (along, edge)):
                    self.props.append(
                        Prop("rock", point, random.uniform(93, 220), random.random() * tau)
                    )

    def xy(self, p: Point) -> tuple[int, int]:
        """Map world coordinates to the texture, with north at high V."""
        return round(p[0] * self.factor), round(p[1] * self.factor)

    def meadows(self) -> None:
        """Layer grassy clearings, moss and flecks of flowers."""
        r = self.random
        self.surface.fill((59, 110, 73))
        for radius, count in ((64, 2700), (18, 10000), (4, 42000)):
            for _ in range(count):
                color = shade(
                    r.choice(((65, 121, 73), (53, 111, 82), (86, 130, 68))), r.uniform(0.89, 1.08)
                )
                pygame.draw.circle(
                    self.surface,
                    color,
                    (r.randrange(SIDE), r.randrange(SIDE)),
                    2 * r.randint(radius // 2, radius),
                )
        for _ in range(9500):
            x, y = r.randrange(SIDE), r.randrange(SIDE)
            color = r.choice(((133, 161, 75), (46, 88, 56), (157, 178, 94), (178, 169, 97)))
            for lean in (-1, 0, 1):
                height = 1 + r.randint(1, 4)
                root = x + lean * 2
                pygame.draw.polygon(
                    self.surface,
                    color,
                    [(root - 1, y), (root + 1, y), (root + lean * 2 + 2, y + height)],
                )

    def river(self) -> None:
        """Draw layered banks and shoals through the objective basins."""
        r = self.random
        for width, color in (
            (440, (50, 89, 79)),
            (385, (82, 141, 120)),
            (336, (78, 172, 159)),
            (284, (40, 133, 145)),
            (220, (36, 112, 137)),
        ):
            pygame.draw.line(
                self.surface,
                color,
                (176, SIDE - 176),
                (SIDE - 176, 176),
                round(width * self.factor * 2.83),
            )
        for _ in range(1250):
            x = 2 * r.randrange(110, SIDE // 2 - 110)
            y = SIDE - x + 2 * r.randrange(-62, 62)
            pygame.draw.line(
                self.surface,
                r.choice(((88, 166, 163), (54, 136, 155), (33, 105, 126))),
                (x, y),
                (x + 2 * r.randrange(2, 17), y + 2),
            )

    def lane(self, line: tuple[Point, ...]) -> None:
        """Blend the verge into a cobbled road with chipped edges."""
        for a, b in pairwise(line):
            self.road_segment(a, b)

    def road_segment(self, a: Point, b: Point) -> None:
        """Pave the strip between adjacent path nodes."""
        r = self.random
        length = dist(a, b)
        dx, dy = (b[0] - a[0]) / length, (b[1] - a[1]) / length

        def tile(t: float, d: float) -> tuple[int, int]:
            """Place a point on the lane tangent and normal."""
            return self.xy((a[0] + t * dx - d * dy, a[1] + t * dy + d * dx))

        for w, c in (
            (350, (98, 136, 70)),
            (304, (132, 143, 80)),
            (260, (154, 142, 95)),
            (219, (131, 122, 91)),
        ):
            pygame.draw.polygon(
                self.surface, c, [tile(0, -w), tile(length, -w), tile(length, w), tile(0, w)]
            )
            for p in (a, b):
                pygame.draw.circle(self.surface, c, self.xy(p), int(w * self.factor))
        for row in range(-3, 4):
            t = float(r.randint(0, 65))
            while t < length:
                size = r.randint(76, 153)
                width = r.randint(26, 35)
                d = 67 * row + r.randint(-4, 4)
                shape = [
                    tile(t + x, d + y)
                    for x, y in (
                        (1, -width + 6),
                        (11, -width),
                        (size - 11, -width + 2),
                        (size - 2, -width + 13),
                        (size - 3, width - 6),
                        (size - 13, width),
                        (4, width - 3),
                    )
                ]
                stone = shade(
                    (152, 143, 119) if abs(row) < 3 else (141, 139, 103), r.uniform(0.93, 1.07)
                )
                pygame.draw.polygon(self.surface, stone, shape)
                # A cool occluded edge and a sunlit bevel separate adjacent pavers.
                pygame.draw.lines(self.surface, shade(stone, 0.81), False, shape[:3])
                pygame.draw.lines(self.surface, shade(stone, 1.14), False, shape[-3:])
                if size > 120:
                    pygame.draw.lines(
                        self.surface,
                        shade(stone, 0.89),
                        False,
                        [
                            shape[2],
                            tile(t + size - 22, d - width + 14),
                            tile(t + size - 41, d - width + 17),
                        ],
                    )
                t += size
        for _ in range(round(length / 6)):
            offset = r.choice((-1, 1)) * r.uniform(217, 377)
            pygame.draw.circle(
                self.surface,
                r.choice(((99, 132, 69), (136, 146, 86), (116, 135, 75))),
                tile(r.uniform(0, length), offset),
                r.randint(1, 5),
            )

    def courts(self) -> None:
        """Place camp clearings, pit sigils and radial stone fountain floors."""
        for camp in self.terrain.camps:
            for radius, color in (
                (415, (100, 123, 73)),
                (346, (120, 121, 73)),
                (303, (131, 116, 76)),
            ):
                pygame.draw.circle(self.surface, color, self.xy(camp), round(radius * self.factor))
            self.camp_stones(camp)
        for pit in self.terrain.pits:
            self.dais(pit, 546, (222, 166, 87))
        for team, center in self.terrain.fountains.items():
            self.dais(center, 1910, TEAMS[team])
            self.props.append(Prop("fountain", center, 110, 0, team))

    def camp_stones(self, center: Point) -> None:
        """Break up the bare circular clearing with half-buried stone steps."""
        for index in range(23):
            angle = tau * index / 23
            distance = 324 + 28 * cos(5 * angle)
            x, y = center
            stones = []
            for offset, delta in ((-27, -0.09), (-21, 0.07), (12, 0.1), (26, 0.04), (18, -0.12)):
                radius = distance + offset
                stones.append(
                    self.xy((x + radius * cos(angle + delta), y + radius * sin(angle + delta)))
                )
            pygame.draw.polygon(self.surface, (101, 106, 76), stones)
            pygame.draw.lines(self.surface, (157, 150, 102), False, stones[2:])

    def dais(self, center: Point, radius: int, color: Color) -> None:
        """Inlay concentric stones with bronze borders."""
        point = self.xy(center)
        r = round(radius * self.factor)
        pygame.draw.circle(self.surface, (64, 81, 91), point, r)
        for i in range(10, 0, -1):
            pygame.draw.circle(
                self.surface,
                shade((121, 138, 133), 0.8 + 0.16 * (i % 2)),
                point,
                int(r * i / 10) - 1,
            )
            for k in range(16):
                a = tau * (k + 0.5 * (i % 2)) / 16
                pygame.draw.line(
                    self.surface,
                    (78, 93, 95),
                    [(point[0] + cos(a) * r * i / 10), (point[1] + sin(a) * r * i / 10)],
                    (point[0] + cos(a) * r * (i - 1) / 10, point[1] + sin(a) * r * (i - 1) / 10),
                )
        # Directional mosaics break the repetition of the courtyard rings.
        for k in range(12):
            angle = tau * k / 12
            facet = [
                (point[0] + r * f * cos(angle + d), point[1] + r * f * sin(angle + d))
                for f, d in ((0.67, 0), (0.78, -0.038), (0.93, 0), (0.78, 0.038))
            ]
            pygame.draw.polygon(self.surface, shade(color, 0.62), facet)
            pygame.draw.lines(self.surface, (184, 162, 109), True, facet)
        for fraction in (0.29, 0.66, 0.97):
            pygame.draw.circle(self.surface, color, point, round(r * fraction), 3)

    def grove(self, outline: tuple[Point, ...], brush: bool) -> None:
        """Fill only authored footprints, leaving passable gaps in the canopy."""
        r = self.random
        coords = [self.xy(p) for p in outline]
        pygame.draw.polygon(self.surface, (53, 90, 42) if brush else (33, 63, 64), coords)
        xs, ys = zip(*outline, strict=True)
        step = 56 if brush else 116
        for x in range(int(min(xs)), int(max(xs)), step):
            for y in range(int(min(ys)), int(max(ys)), step):
                point = (x + r.random() * step, y + r.random() * step)
                if inside(point, outline):
                    model = "reeds" if brush else r.choice(("rock", "rock", "pine"))
                    scale = r.uniform(0.65, 1.2) * step
                    self.props.append(Prop(model, point, scale, r.random() * tau))
                    pygame.draw.circle(
                        self.surface,
                        (39, 69, 38) if brush else (22, 48, 54),
                        self.xy(point),
                        int(scale * self.factor),
                    )
