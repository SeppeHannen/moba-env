"""Player-facing status bars, quick keys, shop and tactical inset."""

from math import ceil, cos, sin, tau
from textwrap import wrap

import pygame

from .camera import Point
from .controls import shop_slot
from .icons import Icons
from .layout import Box, Layout
from .models import GOLD, IVORY, TEAMS, Color
from .view import Entity, Map, View

INK = (12, 24, 39)
PANEL = (25, 44, 58)
MINT = (96, 232, 170)


class Hud:
    def __init__(self, image: pygame.Surface, terrain: Map) -> None:
        """Fit one HUD to the render target."""
        pygame.font.init()
        self.fonts: dict[int, pygame.font.Font] = {}
        self.image = image
        self.icons = Icons()
        self.terrain = terrain
        self.width, self.height = image.get_size()
        self.scale = self.height / 540

    def text(self, label: str, position: Point, size: int = 19, color: Color = IVORY) -> None:
        """Center a glyph run at a display coordinate."""
        height = max(8, round(size * self.scale))
        if height not in self.fonts:
            self.fonts[height] = pygame.font.Font(None, height)
        glyphs = self.fonts[height].render(label, True, color)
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
        h = max(4, 9 * self.scale) if hero else max(3, 5 * self.scale)
        trail = sum(
            c.amount * max(0.0, 1 - (view.player.tick - c.tick) / 12)
            for c in view.player.recent
            if c.actor == unit.identity and c.action == "damage"
        )
        prior = min(1.0, unit.fraction + trail / unit.maximum)
        self.bar((x, y), width, h, prior, (193, 117, 54))
        rect = pygame.Rect(0, 0, width, h)
        rect.center = (x, y)
        fill = rect.inflate(-2, -2)
        fill.width = round(fill.width * unit.fraction)
        pygame.draw.rect(self.image, MINT if own else TEAMS[unit.team], fill)
        if unit.motion and unit.motion.shield:
            pygame.draw.line(
                self.image,
                IVORY,
                rect.bottomleft,
                (rect.left + width * min(1, unit.motion.shield / unit.maximum), rect.bottom),
                2,
            )
        if not unit.vulnerable:
            self.text("X", (x - width / 2 - 5 * self.scale, y), 13, GOLD)
        if hero:
            self.panel((x, y - 11 * self.scale), width, 15 * self.scale)
            for step in range(250, int(unit.maximum), 250):
                px = rect.left + width * step / unit.maximum
                pygame.draw.line(self.image, INK, (px, rect.top), (px, rect.bottom), 1)
            title = next(
                (
                    k.upper()
                    for k in ("airborne", "stun", "root", "slow", "burn", "revealed")
                    if k in unit.statuses
                ),
                f"{unit.level}  {unit.name.upper()}",
            )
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
        pygame.draw.line(
            self.image,
            (43, 119, 145),
            (self.width - side, self.height - side),
            (self.width, self.height),
            max(2, round(side * 0.06)),
        )
        self.image.set_clip(pygame.Rect(self.width - side, self.height - side, side, side))
        for camp in self.terrain.camps:
            pygame.draw.circle(
                self.image, (165, 155, 105), project(camp, size), max(1, round(self.scale * 1.7))
            )
        for wall in self.terrain.walls:
            pygame.draw.polygon(self.image, (11, 29, 39), [project(p, size) for p in wall])
        for pit in self.terrain.pits:
            pygame.draw.circle(self.image, GOLD, project(pit, size), max(2, round(side * 0.042)), 1)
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
            if unit.kind == "champion":
                r = max(6, round(self.scale * 11))
                tile = self.icons.tile(unit.name, r)
                box = tile.get_rect(center=project(unit.position, size))
                self.image.blit(tile, box)
                pygame.draw.rect(self.image, color, box.inflate(2, 2), 1)
        for cue in view.player.effects:
            if cue.kind == "ping":
                pygame.draw.circle(
                    self.image,
                    GOLD,
                    project(cue.position, size),
                    round(5 + 3 * sin(view.player.tick * 0.45)),
                    2,
                )

        corners = [(0.0, 0.0), (self.width, 0.0), display.size, (0.0, self.height)]
        pygame.draw.lines(
            self.image, IVORY, True, [project(view.camera.ground(p), size) for p in corners]
        )
        self.image.set_clip(None)
        pygame.draw.rect(
            self.image, (165, 139, 92), (self.width - side, self.height - side, side, side), 2
        )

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
            tile = self.icons.tile(item.identifier, round(self.scale * 31))
            self.image.blit(tile, tile.get_rect(midleft=(rect.left + 5, rect.centery)))
            self.text(
                item.name, (rect.centerx + 12 * self.scale, rect.centery - 9 * self.scale), 17
            )
            if rect.collidepoint(view.cursor):
                self.message(item.description, 0.93)
            self.text(
                f"{item.cost:.0f} gold", (rect.centerx, rect.centery + 10 * self.scale), 16, GOLD
            )

    def frame(self, box: Box, color: Color = INK) -> pygame.Rect:
        """Fill a gold-edged interface well."""
        rect = pygame.Rect(box)
        pygame.draw.rect(self.image, color, rect, border_radius=4)
        pygame.draw.rect(
            self.image, (136, 118, 78), rect, max(1, round(self.scale)), border_radius=4
        )
        return rect

    def message(self, text: str, fraction: float) -> None:
        """Place one short action or shop message at a fixed vertical fraction."""
        width = min(self.width * 0.9, (len(text) * 7 + 30) * self.scale)
        pos = (self.width / 2, self.height * fraction)
        self.panel(pos, width, 22 * self.scale)
        self.text(text, pos, 16, GOLD)

    def skill(
        self, view: View, index: int, key: str, name: str, delay: float, total: float, rank: int
    ) -> None:
        """Draw a glowing hotkey, radial timer and spendable skill point."""
        layout = Layout(view.camera.display)
        rect = pygame.Rect(layout.skill(index))
        self.image.blit(self.icons.tile(name, rect.width), rect)
        s = self.scale
        if not rank or delay > 0:
            dark = pygame.Surface(rect.size, pygame.SRCALPHA)
            fraction = min(1.0, delay / max(0.01, total)) if rank else 1.0
            center = dark.get_rect().center
            points = [
                (
                    center[0] + rect.width * sin(tau * i * fraction / 40),
                    center[1] - rect.width * cos(tau * i * fraction / 40),
                )
                for i in range(41)
            ]
            pygame.draw.polygon(dark, (4, 9, 23, 177), [center, *points])
            self.image.blit(dark, rect)
            if delay:
                self.text(str(ceil(delay)), rect.center, 18)
        hot = rect.collidepoint(view.cursor) or view.preview == key.lower()
        pygame.draw.rect(self.image, GOLD if hot else (98, 120, 125), rect, 2 if hot else 1)
        pos = (rect.right - 5 * s, rect.bottom - 4 * s)
        self.panel(pos, 11 * s, 11 * s)
        self.text(key, pos, 13)
        if index < 4:
            for i in range(3 if key == "R" else 5):
                pygame.draw.rect(
                    self.image,
                    GOLD if i < rank else (57, 69, 76),
                    (rect.left + i * 6 * s, rect.bottom + s, 5 * s, max(1, 2 * s)),
                )
            if view.player.skill_points:
                level = self.frame(layout.upgrade(index), (92, 65, 21))
                self.text("+", level.center, 22, GOLD)

    def tray(self, view: View) -> None:
        """Compose the player's portrait, resource bars, abilities and equipment."""
        layout = Layout(view.camera.display)
        p = view.player
        self.frame(layout.tray)
        face = pygame.Rect(layout.box(-187, -76, 64, 64))
        self.image.blit(self.icons.tile(p.champion.name, face.width), face)
        pygame.draw.rect(self.image, GOLD, face, 2, border_radius=4)
        level = (face.right - 6 * self.scale, face.bottom - 4 * self.scale)
        self.panel(level, 22 * self.scale, 17 * self.scale)
        self.text(str(p.level), level, 18, GOLD)
        for i, a in enumerate(p.abilities):
            self.skill(view, i, a.slot, a.name, a.cooldown, a.duration, a.rank)
        for i, (name, delay, key) in enumerate(
            (("flash", p.flash, "D"), (p.spell, p.spell_cooldown, "F")), 4
        ):
            self.skill(view, i, key, name.title(), delay, self.terrain.summoners[name][1], 1)
        for index, item in enumerate(p.items):
            rect = self.frame(layout.item(index), PANEL)
            if item:
                self.image.blit(self.icons.tile(item, rect.width - 2), rect.inflate(-2, -2))
            else:
                self.text(str(index + 1), rect.center, 12, (95, 117, 132))
        gold = self.frame(layout.shop, (54, 47, 32))
        self.text(f"{int(p.gold)} G   P", gold.center, 16, GOLD)
        for y, amount, limit, color in (
            (-21, p.champion.health, p.champion.maximum, (23, 128, 81)),
            (-9, p.mana, p.maximum_mana, (28, 92, 175)),
        ):
            pos = (self.width / 2 - 5 * self.scale, self.height + y * self.scale)
            self.bar(pos, 222 * self.scale, 13 * self.scale, amount / limit, color)
            self.text(f"{int(amount)} / {int(limit)}", pos, 13)

    def team(self, view: View, hover: Entity | None) -> None:
        """Show allied health, current target, team scores and game time."""
        p = view.player
        seconds = p.tick // 20
        s = self.scale
        self.panel((self.width / 2, 15 * s), 216 * s, 31 * s)
        self.text(
            f"{p.kills[0]}       /       {seconds // 60:02}:{seconds % 60:02}       /       {p.kills[1]}",
            (self.width / 2, 16 * s),
            22,
        )
        allies = [
            u for u in p.entities if u.kind == "champion" and u.team == p.team and u.seat != p.seat
        ]
        for i, ally in enumerate(allies):
            box = pygame.Rect(Layout(view.camera.display).ally(i))
            self.image.blit(self.icons.tile(ally.name, box.width), box)
            pygame.draw.rect(self.image, TEAMS[p.team], box, 1)
            self.bar((box.centerx, box.bottom + 2 * s), box.width, 6 * s, ally.fraction, MINT)
        self.panel((90 * s, self.height - 40 * s), 180 * s, 80 * s)
        selected = hover or next(
            (u for u in p.entities if view.last and u.identity == view.last.target), None
        )
        if selected:
            self.text(
                selected.name.replace("_", " ").upper(), (90 * s, self.height - 57 * s), 19, GOLD
            )
            self.bar(
                (90 * s, self.height - 37 * s),
                154 * s,
                11 * s,
                selected.fraction,
                TEAMS[selected.team],
            )
            self.text(
                f"{int(selected.health)} / {int(selected.maximum)}",
                (90 * s, self.height - 19 * s),
                16,
            )
        else:
            self.text(
                f"{p.champion.name.upper()}    ·    {p.role.upper()}",
                (90 * s, self.height - 60 * s),
                18,
                GOLD,
            )
            self.text(
                f"Attack   {p.attack_damage:.0f}    Range   {p.attack_range:.0f}",
                (90 * s, self.height - 39 * s),
                16,
            )
            self.text(
                f"T   Ward ×{p.wards}       B   Recall", (90 * s, self.height - 17 * s), 15, MINT
            )

    def scoreboard(self, view: View) -> None:
        """Show visible champions only and keep unrevealed enemy slots empty."""
        p = view.player
        s = self.scale
        x, y = self.width / 2, self.height / 2
        self.panel((x, y), 548 * s, 292 * s)
        self.text("BASIN    /    MATCH", (x, y - 121 * s), 21, GOLD)
        for side, team in enumerate(("blue", "red")):
            cx = x + (side - 0.5) * 259 * s
            self.text(
                f"{team.upper()}    {p.kills[side]} kills    {p.embers[side]} embers",
                (cx, y - 90 * s),
                17,
                TEAMS[team],
            )
            for i, seat in enumerate(self.terrain.seats[team]):
                unit = next((u for u in p.entities if u.seat == seat), None)
                row = (cx, y + (i * 36 - 53) * s)
                self.panel(row, 244 * s, 32 * s, PANEL)
                self.text(
                    f"{unit.name.title()}    Lv {unit.level}    {unit.health:.0f} HP"
                    if unit
                    else "Out of sight",
                    row,
                    17,
                )
        if p.titan:
            self.text(f"Titan blessing    {p.titan:.0f}s", (x, y + 119 * s), 17, GOLD)

    def tooltip(self, view: View) -> None:
        """Wrap catalog descriptions without covering the hovered skill."""
        layout = Layout(view.camera.display)
        p = view.player
        description = ""
        for index, a in enumerate(p.abilities):
            if pygame.Rect(layout.skill(index)).collidepoint(view.cursor):
                description = f"{a.slot}   {a.name}   {a.mana:g} MP   {a.targeting.replace('_', ' ')}  {a.reach:g}   {a.description}"
        for index, name in enumerate(("flash", p.spell), 4):
            if pygame.Rect(layout.skill(index)).collidepoint(view.cursor):
                description = self.terrain.summoners[name][0]
        for index, key in enumerate(p.items):
            if key and pygame.Rect(layout.item(index)).collidepoint(view.cursor):
                item = next(i for i in self.terrain.items if i.identifier == key)
                description = f"{item.name}   {item.description}"
        if description:
            lines = wrap(description, 57)
            s = self.scale
            y = self.height - (104 + len(lines) * 16) * s
            self.panel(
                (self.width / 2, y + len(lines) * 8 * s), 412 * s, (len(lines) * 16 + 14) * s
            )
            for i, line in enumerate(lines):
                self.text(
                    line, (self.width / 2, y + (i * 16 + 8) * s), 16, GOLD if not i else IVORY
                )

    def notices(self, view: View) -> None:
        """Keep action refusals, recall, deaths and purchases apparent."""
        p = view.player
        message = view.feedback.replace("_", " ")
        if p.outcome:
            message = (
                "Draw" if p.outcome == "draw" else ("Victory" if p.outcome == p.team else "Defeat")
            )
        elif p.respawn is not None:
            message = f"Respawn   {p.respawn:.1f}"
        elif p.recall is not None:
            message = f"Recall   {p.recall:.1f}"
            self.bar(
                (self.width / 2, self.height * 0.75),
                232 * self.scale,
                10 * self.scale,
                min(1, p.recall / self.terrain.recall_seconds),
                MINT,
            )
        elif view.preview:
            message = f"Aiming   {view.preview.upper()}    ·    Right-click to cancel"
        elif (
            not message
            and view.last
            and p.tick - view.last.tick < 16
            and view.last.action in ("buy", "sell", "level_up", "use_potion", "place_ward")
        ):
            message = {
                "buy": "Purchased",
                "sell": "Sold",
                "level_up": "Ability upgraded",
                "use_potion": "Potion used",
                "place_ward": "Ward placed",
            }[view.last.action]
        if message:
            self.message(message, 0.06 if view.shopping else 0.1)

    def status(self, view: View, hover: Entity | None) -> None:
        """Compose the normal HUD, modal layer and context-sensitive pointer."""
        for cue in view.player.recent:
            age = view.player.tick - cue.tick
            if cue.action in ("gold", "level") and cue.actor == view.player.champion.identity:
                x, y = self.width / 2, self.height - 104 * self.scale
                if cue.action == "level":
                    y -= 20 * self.scale
                self.text(
                    f"+{int(cue.amount)} G" if cue.action == "gold" else "LEVEL UP",
                    (x, y - age * self.scale),
                    19,
                    GOLD,
                )
        self.minimap(view)
        self.team(view, hover)
        self.tray(view)
        if view.shopping:
            self.shop(view)
        elif "tab" in view.held:
            self.scoreboard(view)
        else:
            self.tooltip(view)
        self.notices(view)
        self.cursor(view, hover)

    def cursor(self, view: View, hover: Entity | None) -> None:
        """Use an attack blade, friendly pointer or a targeting reticle."""
        x, y = view.cursor
        s = self.scale
        enemy = hover and hover.team != view.player.team
        if view.preview:
            pygame.draw.circle(self.image, IVORY, (x, y), 11 * s, 2)
            pygame.draw.circle(self.image, GOLD, (x, y), 3 * s)
        else:
            color = TEAMS["red"] if enemy else MINT if hover else GOLD
            shape = (
                [(0, 0), (13, 6), (15, 12), (21, 9), (10, 21), (11, 15), (6, 13)]
                if enemy
                else [(0, 0), (6, 21), (10, 12), (20, 9)]
            )
            points = [(x + u * s, y + v * s) for u, v in shape]
            pygame.draw.polygon(self.image, color, points)
            pygame.draw.lines(self.image, INK, True, points, max(1, round(s)))
