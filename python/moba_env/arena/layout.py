"""One display-space layout for HUD painting, mouse hits and reconstruction masks."""

from dataclasses import dataclass

from .camera import Display, Point

Box = tuple[int, int, int, int]


def contains(box: Box, point: Point) -> bool:
    """Return whether a cursor lies within a half-open panel."""
    x, y, w, h = box
    return x <= point[0] < x + w and y <= point[1] < y + h


@dataclass(frozen=True)
class Layout:
    display: Display

    @property
    def scale(self) -> float:
        """Fit baseline HUD coordinates to the current camera frame."""
        return self.display.height / 540

    def box(self, x: float, y: float, width: float, height: float) -> Box:
        """Position a panel relative to bottom center at the reference resolution."""
        s = self.scale
        return (
            round(self.display.width / 2 + x * s),
            round(self.display.height + y * s),
            round(width * s),
            round(height * s),
        )

    @property
    def tray(self) -> Box:
        """Return the spell and resources panel."""
        return self.box(-194, -87, 388, 87)

    def skill(self, index: int) -> Box:
        """Lay out the four abilities and two summoner spells."""
        if index < 4:
            return self.box(-114 + index * 39, -70, 35, 35)
        return self.box(46 + (index - 4) * 30, -66, 27, 27)

    def upgrade(self, index: int) -> Box:
        """Give each rank button its own area above the icon."""
        return self.box(-107 + index * 39, -86, 21, 15)

    def item(self, index: int) -> Box:
        """Lay out the six inventory icons next to the spells."""
        return self.box(109 + 27 * (index % 3), -78 + 27 * (index // 3), 24, 24)

    @property
    def shop(self) -> Box:
        """Return the clickable gold counter."""
        return self.box(108, -23, 82, 20)

    def ally(self, index: int) -> Box:
        """Place teammate portraits on the left edge."""
        s = self.scale
        return round(7 * s), round((120 + 42 * index) * s), round(32 * s), round(32 * s)

    @property
    def inspection(self) -> Box:
        """Reserve the upper left for the pinned target."""
        s = self.scale
        return 0, 0, round(246 * s), round(108 * s)

    def equipment(self, index: int) -> Box:
        """Place one inspected inventory slot."""
        s = self.scale
        return round((65 + 29 * index) * s), round(49 * s), round(26 * s), round(26 * s)

    @property
    def score(self) -> Box:
        """Place the team counters and game clock in the upper right."""
        s = self.scale
        return self.display.width - round(338 * s), 0, round(338 * s), round(28 * s)

    def panels(self, inspecting: bool = False) -> tuple[Box, ...]:
        """Reserve the same persistent panels for scene picking and health bars."""
        width, height = self.display.size
        side = int(self.display.minimap_side)
        stats = (
            0,
            height - round(80 * self.scale),
            min(round(154 * self.scale), self.tray[0]),
            round(80 * self.scale),
        )
        return (
            self.tray,
            self.score,
            stats,
            (width - side, height - side, side, side),
            *(self.ally(i) for i in range(4)),
            *((self.inspection,) if inspecting else ()),
        )
