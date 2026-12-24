"""Player-facing status bars, quick keys, shop and tactical inset."""

from functools import lru_cache

import pygame

from .camera import Point
from .controls import shop_slot
from .models import GOLD, IVORY, TEAMS, Color
from .view import Entity, Map, View

INK = (12, 24, 39)
PANEL = (25, 44, 58)
MINT = (96, 232, 170)


@lru_cache(maxsize=32)
def font(height: int) -> pygame.font.Font:
    """Reuse the bundled font for each size."""
    return pygame.font.Font(None, height)


class Hud:
    def __init__(self, image: pygame.Surface, terrain: Map) -> None:
        """Fit one HUD to the render target."""
        pygame.font.init()
        self.image = image
        self.terrain = terrain
        self.width, self.height = image.get_size()
        self.scale = self.height / 540

    def text(self, label: str, position: Point, size: int = 19, color: Color = IVORY) -> None:
        """Center a glyph run at a display coordinate."""
        glyphs = font(max(10, round(size * self.scale))).render(label, True, color)
        self.image.blit(glyphs, glyphs.get_rect(center=position))

    def panel(self, center: Point, width: float, height: float, color: Color = INK) -> pygame.Rect:
        """Draw a panel and return its interior bounds."""
        box = pygame.Rect(0, 0, width, height)
        box.center = center
        pygame.draw.rect(self.image, color, box, border_radius=4)
        return box

    def bar(
        self, center: Point, width: float, height: float, fraction: float, color: Color
    ) -> None:
        """Draw a bounded fraction with a dark border."""
        box = self.panel(center, width, height).inflate(-2, -2)
        box.width = round(box.width * max(0.0, min(1.0, fraction)))
        pygame.draw.rect(self.image, color, box)

    def label(self, view: View, unit: Entity, position: Point) -> None:
        """Draw a health bar anchored above the mesh."""
        hero = unit.kind == "champion"
        x, y = position
        anchor = view.bar_anchor(unit)
        if abs(y - anchor[1]) > 5:
            pygame.draw.line(self.image, INK, (x, y), anchor)

        own = unit.identity == view.player.champion.identity
        width = unit.bar_width * self.scale
        self.bar(
            (x, y), width, max(4, 8 * self.scale), unit.fraction, MINT if own else TEAMS[unit.team]
        )
        if hero:
            self.panel((x, y - 11 * self.scale), width, 15 * self.scale)
            title = "AIRBORNE" if unit.lift else unit.name.upper()
            self.text(title, (x, y - 11 * self.scale), 15, GOLD if own else IVORY)
            if unit.winding_up:
                pygame.draw.line(
                    self.image,
                    GOLD,
                    (x - width / 2, y + 5 * self.scale),
                    (x + width / 2, y + 5 * self.scale),
                    2,
                )

    def minimap(self, view: View) -> None:
        """Show teammates, known structures, visible opponents and the viewport."""
        display = view.camera.display
        size = self.terrain.size
        project = display.minimap
        side = self.height * 0.265
        self.panel((self.width - side / 2, self.height - side / 2), side, side, (22, 57, 55))
        for line in self.terrain.lanes.values():
            pygame.draw.lines(
                self.image,
                (94, 114, 97),
                False,
                [project(p, size) for p in line],
                max(1, int(side * 0.042)),
            )
        for unit in sorted(view.player.entities, key=lambda u: u.kind == "champion"):
            if unit.health <= 0:
                continue
            radius = 4 if unit.kind == "champion" else 1 if unit.kind == "minion" else 2
            color = MINT if unit.identity == view.player.champion.identity else TEAMS[unit.team]
            pygame.draw.circle(
                self.image, color, project(unit.position, size), max(1, round(radius * self.scale))
            )
        self.image.set_clip(pygame.Rect(self.width - side, self.height - side, side, side))
        corners = [(0.0, 0.0), (self.width, 0.0), display.size, (0.0, self.height)]
        pygame.draw.lines(
            self.image, IVORY, True, [project(view.camera.ground(p), size) for p in corners]
        )
        self.image.set_clip(None)

    def shop(self, view: View) -> None:
        """Display click targets for buying and hotkeys for selling."""
        self.panel((self.width / 2, self.height * 0.475), self.width * 0.9, self.height * 0.85)
        self.text(
            f"ARMORY     /     {view.player.gold:.0f} gold     /     1–6 sell     P close",
            (self.width / 2, self.height * 0.11),
            23,
            GOLD,
        )
        for index, item in enumerate(self.terrain.items):
            rect = pygame.Rect(shop_slot(view.camera.display, index))
            color = (54, 88, 102) if rect.collidepoint(view.cursor) else PANEL
            pygame.draw.rect(self.image, color, rect, border_radius=5)
            self.text(item.name, (rect.centerx, rect.centery - 9 * self.scale))
            self.text(
                f"{item.cost:.0f} gold", (rect.centerx, rect.centery + 10 * self.scale), 16, GOLD
            )

    def status(self, view: View) -> None:
        """Show cooldowns, level, resources, inventory, match time and feedback."""
        player = view.player
        unit = player.champion
        w, h, s = self.width, self.height, self.scale
        seconds = player.tick // 20
        self.panel((w / 2, 15 * s), 216 * s, 32 * s)
        self.text(
            f"{player.kills[0]}       /       {seconds // 60:02}:{seconds % 60:02}       /       {player.kills[1]}",
            (w / 2, 16 * s),
            22,
        )
        self.panel((w / 2, h - 42 * s), 388 * s, 89 * s)
        self.text(
            f"{unit.name.upper()}   LV {player.level}     {int(player.gold)} G     P  SHOP     T  WARD ×{player.wards}",
            (w / 2, h - 74 * s),
            16,
            GOLD,
        )
        slots = [(a.slot, a.cooldown, a.rank) for a in player.abilities] + [
            ("D", player.flash, 1),
            ("F", player.spell_cooldown, 1),
        ]
        for index, (key, delay, rank) in enumerate(slots):
            x = w / 2 + (index - 2.5) * 50 * s
            self.panel(
                (x, h - 46 * s), 46 * s, 35 * s, (43, 93, 106) if rank and not delay else PANEL
            )
            self.text(
                f"{key} {delay:.0f}" if delay else key,
                (x, h - 46 * s),
                18,
                IVORY if rank else (148, 156, 162),
            )
            if index < 4:
                self.text("·" * rank, (x, h - 34 * s), 16, GOLD)
        self.bar((w / 2, h - 20 * s), 292 * s, max(4, 10 * s), unit.fraction, MINT)
        self.bar(
            (w / 2, h - 10 * s),
            292 * s,
            max(4, 7 * s),
            player.mana / player.maximum_mana,
            (67, 162, 243),
        )
        self.panel((90 * s, h - 40 * s), 180 * s, 80 * s)
        for index, item in enumerate(player.items):
            self.text(
                f"{index + 1} {item.replace('_', ' ') if item else '—'}",
                ((46 + 86 * (index % 2)) * s, h - (63 - 22 * (index // 2)) * s),
                13,
            )
        self.minimap(view)
        for index, ability in enumerate(player.abilities):
            x = w / 2 + (index - 2.5) * 50 * s
            if abs(view.cursor[0] - x) < 23 * s and abs(view.cursor[1] - h + 46 * s) < 17 * s:
                self.panel((w / 2, h - 117 * s), 340 * s, 50 * s)
                self.text(
                    f"{ability.slot}   {ability.name}   /   Rank {ability.rank}",
                    (w / 2, h - 128 * s),
                    19,
                    GOLD,
                )
                self.text(
                    f"{ability.targeting.replace('_', ' ')}   ·   {ability.reach:g} range   ·   {ability.mana:g} mana",
                    (w / 2, h - 107 * s),
                    17,
                )
        if view.shopping:
            self.shop(view)
        message = view.feedback.replace("_", " ")
        if player.respawn is not None:
            message = f"Respawn   {player.respawn:.1f}"
        elif player.recall is not None:
            message = f"Recall   {player.recall:.1f}"
        elif player.skill_points and not message:
            message = "Level up    Ctrl + Q / W / E / R"
        if message:
            self.panel((w / 2, 52 * s), 228 * s, 24 * s)
            self.text(message, (w / 2, 52 * s), 17, GOLD)
        x, y = view.cursor
        pygame.draw.polygon(
            self.image, INK, [(x, y), (x + 6, y + 21), (x + 10, y + 11), (x + 19, y + 9)]
        )
        pygame.draw.polygon(
            self.image, GOLD, [(x + 2, y + 2), (x + 6, y + 17), (x + 9, y + 9), (x + 15, y + 9)]
        )
