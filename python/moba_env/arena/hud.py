"""Player-facing status bars, quick keys, shop and tactical inset."""

from collections.abc import Iterator
from math import ceil, cos, sin, tau
from textwrap import wrap
from typing import NamedTuple

import pygame

from .camera import Point
from .icons import Icons
from .layout import Box, Layout
from .models import GOLD, IVORY, TEAMS, Color
from .shop_render import Storefront
from .view import Entity, Map, View

INK = (12, 24, 39)
PANEL = (25, 44, 58)
MINT = (96, 232, 170)


class CombatLabel(NamedTuple):
    point: Point
    text: str
    color: Color
    size: int
    age: int
    personal: bool


def combat_labels(view: View) -> Iterator[CombatLabel]:
    """Prioritize personal hits and awards over incidental damage to nearby units."""
    # Own hits keep the individual post-mitigation amounts. Suppress the
    # corresponding aggregate HP delta, even when other units hit at once.
    own = {
        c.actor
        for c in view.player.recent
        if c.action in ("dealt", "blocked") and view.player.tick - c.tick < 15
    }
    priority = {"last_hit": 3, "dealt": 2, "blocked": 1, "damage": 0}
    recent = sorted(
        (c for c in view.player.recent if c.action in priority),
        key=lambda c: (priority[c.action], c.tick),
        reverse=True,
    )
    ambient = set()
    for cue in recent:
        age = view.player.tick - cue.tick
        point = cue.origin
        if cue.action == "last_hit" and cue.destination:
            point = cue.destination
            label, color, size = f"+{round(cue.amount)} G", GOLD, 20
        elif cue.action == "dealt" and age < 15:
            label, color, size = str(round(cue.amount)), (255, 190, 90), 22
        elif cue.action == "blocked" and age < 15:
            label, color, size = f"[{round(cue.amount)}]", (142, 222, 255), 18
        elif cue.action == "damage" and cue.amount >= 1 and age < 10:
            if cue.actor in own or cue.actor in ambient:
                continue
            ambient.add(cue.actor)
            label, color, size = (
                str(round(cue.amount)),
                (255, 157, 113) if cue.team == view.player.team else IVORY,
                16,
            )
        else:
            continue
        yield CombatLabel(point, label, color, size, age, cue.action != "damage")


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

    def scene_text(self, label: str, center: Point, size: int, color: Color) -> None:
        """Outline text drawn over moving units without an opaque background."""
        for dx, dy in ((-1, 0), (1, 0), (0, 1), (0, -1)):
            self.text(label, (center[0] + dx, center[1] + dy), size, INK)
        self.text(label, center, size, color)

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
        if abs(y - anchor[1]) > 5 or abs(x - anchor[0]) > 5:
            pygame.draw.aaline(self.image, INK, (x, y), anchor)
            pygame.draw.circle(self.image, TEAMS[unit.team], anchor, max(1, 2 * self.scale))

        own = unit.identity == view.player.champion.identity
        width = unit.bar_width * self.scale
        h = max(4, 9 * self.scale) if hero else max(4, 7 * self.scale)
        trail = sum(
            c.amount * max(0.0, 1 - (view.player.tick - c.tick) / 12)
            for c in view.player.recent
            if c.actor == unit.identity and c.action == "damage"
        )
        prior = min(1.0, unit.fraction + trail / unit.maximum)
        self.bar((x, y), width, h, prior, (211, 147, 78))
        rect = pygame.Rect(0, 0, width, h)
        rect.center = (x, y)
        fill = rect.inflate(-2, -2)
        fill.width = max(1, round(fill.width * unit.fraction))
        color = MINT if own else TEAMS[unit.team]
        pygame.draw.rect(self.image, color, fill)
        pygame.draw.line(
            self.image,
            tuple(min(255, v + 42) for v in color),
            fill.topleft,
            (fill.right - 1, fill.top),
        )
        if unit.kind == "minion" and unit.winding_up and unit.motion:
            pygame.draw.line(self.image, INK, rect.bottomleft, rect.bottomright, 2)
            pygame.draw.line(
                self.image,
                IVORY,
                rect.bottomleft,
                (rect.left + width * unit.motion.windup, rect.bottom),
                1,
            )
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
            center = (x, y - 11 * self.scale)
            plate = pygame.Surface((width, 15 * self.scale))
            plate.fill(INK)
            plate.set_alpha(100)
            self.image.blit(plate, plate.get_rect(center=center))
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
            if unit.motion and unit.motion.casting:
                title = unit.motion.casting.name
            self.scene_text(title, center, 15, GOLD if own else IVORY)
            if unit.motion and unit.motion.casting:
                cast = unit.motion.casting
                self.bar((x, y + 7 * self.scale), width, 6 * self.scale, cast.progress, GOLD)
            elif unit.winding_up:
                pygame.draw.line(
                    self.image,
                    GOLD,
                    (x - width / 2, y + 5 * self.scale),
                    (
                        x - width / 2 + width * (unit.motion.windup if unit.motion else 1),
                        y + 5 * self.scale,
                    ),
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
        thresholds = self.terrain.xp_to_next
        progress = p.experience / thresholds[p.level - 1] if p.level <= len(thresholds) else 1.0
        self.bar(
            (face.centerx, self.height - 5 * self.scale),
            face.width,
            7 * self.scale,
            progress,
            (175, 109, 245),
        )
        for i, a in enumerate(p.abilities):
            self.skill(view, i, a.slot, a.name, a.cooldown, a.duration, a.rank)
        for i, (name, delay, key) in enumerate(
            (("flash", p.flash, "D"), (p.spell, p.spell_cooldown, "F")), 4
        ):
            self.skill(view, i, key, name.title(), delay, self.terrain.summoners[name][1], 1)
        for index, held in enumerate(p.champion.equipment):
            rect = self.frame(layout.item(index), PANEL)
            if held:
                self.image.blit(
                    self.icons.tile(held.identifier, rect.width - 2), rect.inflate(-2, -2)
                )
                if held.count > 1:
                    self.text(
                        str(held.count),
                        (rect.right - 4 * self.scale, rect.bottom - 4 * self.scale),
                        15,
                    )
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

    def team(self, view: View) -> None:
        """Show team scores, game time, allies and the player's current stats."""
        p = view.player
        layout = Layout(view.camera.display)
        seconds = p.tick // 20
        s = self.scale
        score = self.frame(layout.score)
        for index, team in enumerate(("blue", "red")):
            self.text(
                str(p.kills[index]),
                (score.left + (22 + 56 * index) * s, score.centery),
                21,
                TEAMS[team],
            )
        self.text("vs", (score.left + 50 * s, score.centery), 15)
        own = p.personal
        self.text(
            f"{own.kills} / {own.deaths} / {own.assists}", (score.left + 144 * s, score.centery), 18
        )
        self.text(f"{own.minion_kills} CS", (score.left + 222 * s, score.centery), 16, MINT)
        self.text(
            f"{seconds // 60:02}:{seconds % 60:02}", (score.right - 40 * s, score.centery), 21, GOLD
        )
        allies = [
            u for u in p.entities if u.kind == "champion" and u.team == p.team and u.seat != p.seat
        ]
        for i, ally in enumerate(allies):
            box = pygame.Rect(layout.ally(i))
            self.image.blit(self.icons.tile(ally.name, box.width), box)
            pygame.draw.rect(self.image, TEAMS[p.team], box, 1)
            self.bar((box.centerx, box.bottom + 2 * s), box.width, 6 * s, ally.fraction, MINT)
        width = min(154 * s, layout.tray[0])
        self.frame((0, round(self.height - 80 * s), round(width), round(80 * s)))
        stats = [
            f"AD  {p.attack_damage:.0f}",
            f"AP  {p.ability_power:.0f}",
            f"AR  {p.armor:.0f}",
            f"MR  {p.resistance:.0f}",
            f"AS  {p.attack_speed:.2f}",
            f"AH  {p.haste:.0f}",
            f"MS  {p.move_speed:.0f}",
            f"T  ×{p.wards}",
        ]
        for i, label in enumerate(stats):
            self.text(
                label,
                ((0.25 + (i % 2) * 0.5) * width, self.height - (69 - (i // 2) * 19) * s),
                16,
                GOLD if i % 2 == 0 else MINT,
            )
        if view.inspected:
            self.inspect(layout, view.inspected)

    def inspect(self, layout: Layout, target: Entity) -> None:
        """Pin a visible target's current equipment, health, resource and effects."""
        s = self.scale
        self.frame(layout.inspection)
        color = TEAMS[target.team]
        if target.kind == "champion":
            side = round(49 * s)
            self.image.blit(self.icons.tile(target.name, side), (6 * s, 7 * s))
            self.text(f"Lv {target.level}", (30 * s, 67 * s), 17, GOLD)
        self.text(target.name.replace("_", " ").upper(), (117 * s, 13 * s), 17, GOLD)
        if target.equipment:
            self.text(f"{int(target.mana)} MP", (202 * s, 13 * s), 15, (105, 197, 255))
        self.bar((151 * s, 32 * s), 174 * s, 17 * s, target.fraction, color)
        self.text(f"{int(target.health)} / {int(target.maximum)}", (151 * s, 32 * s), 16)
        for i, slot in enumerate(target.equipment):
            rect = self.frame(layout.equipment(i), PANEL)
            if slot:
                self.image.blit(
                    self.icons.tile(slot.identifier, rect.width - 2), rect.inflate(-2, -2)
                )
                if slot.count > 1:
                    self.text(str(slot.count), rect.bottomright, 15, GOLD)
        effects = self.effect_summary(target)
        for index, line in enumerate(wrap(effects, 39)[:2]):
            self.text(line, (123 * s, (85 + 14 * index) * s), 14, MINT)

    @staticmethod
    def effect_summary(target: Entity) -> str:
        """Describe timed conditions and public protection for panels and tooltips."""
        effects = [f"{name} {seconds:.1f}s" for name, seconds in target.timers]
        if not effects:
            effects = [name.replace("_", " ") for name in target.statuses]
        if not target.vulnerable:
            effects.append("Protected")
        if target.motion and target.motion.shield and not target.timers:
            effects.append(f"Shield {int(target.motion.shield)}")
        return "   /   ".join(effects) or "No active effects"

    def scoreboard(self, view: View) -> None:
        """Show visible champions only and keep unrevealed enemy slots empty."""
        p = view.player
        s = self.scale
        x, y = self.width / 2, self.height / 2
        self.panel((x, y), 654 * s, 292 * s)
        self.text("BASIN    /    MATCH", (x, y - 121 * s), 21, GOLD)
        for side, team in enumerate(("blue", "red")):
            cx = x + (side - 0.5) * 321 * s
            self.text(
                f"{team.upper()}    {p.kills[side]} kills    {p.embers[side]} embers",
                (cx, y - 90 * s),
                17,
                TEAMS[team],
            )
            for i, seat in enumerate(self.terrain.seats[team]):
                unit = next((u for u in p.entities if u.seat == seat), None)
                row = (cx, y + (i * 36 - 53) * s)
                rect = self.panel(row, 314 * s, 32 * s, PANEL)
                if unit is None:
                    self.text("Out of sight", row, 16)
                    continue
                self.image.blit(
                    self.icons.tile(unit.name, round(27 * s)), (rect.left + 3 * s, rect.top + 2 * s)
                )
                self.text(
                    f"{unit.name.title()}   Lv {unit.level}", (cx - 73 * s, row[1] - 5 * s), 15
                )
                self.bar((cx - 73 * s, row[1] + 6 * s), 94 * s, 7 * s, unit.fraction, TEAMS[team])
                for index, slot in enumerate(unit.equipment):
                    cell = self.panel((cx + (28 * index) * s, row[1]), 26 * s, 26 * s)
                    if slot:
                        self.image.blit(self.icons.tile(slot.identifier, cell.width), cell)
        if p.titan:
            self.text(f"Titan blessing    {p.titan:.0f}s", (x, y + 119 * s), 17, GOLD)

    def tooltip(self, view: View) -> None:
        """Wrap catalog descriptions without covering the hovered skill."""
        layout = Layout(view.camera.display)
        p = view.player
        description = ""
        for index, a in enumerate(p.abilities):
            if pygame.Rect(layout.skill(index)).collidepoint(view.cursor):
                timing = f"{a.cast_ticks / 20:g}s cast" if a.cast_ticks else "Instant"
                description = f"{timing}   {a.slot}   {a.name}   {a.mana:g} MP   {a.targeting.replace('_', ' ')}  {a.reach:g}   {a.description}"
        for index, name in enumerate(("flash", p.spell), 4):
            if pygame.Rect(layout.skill(index)).collidepoint(view.cursor):
                description = self.terrain.summoners[name][0]
        for index, key in enumerate(p.items):
            if key and pygame.Rect(layout.item(index)).collidepoint(view.cursor):
                item = next(i for i in self.terrain.items if i.identifier == key)
                description = f"{item.name}   {item.description}"
        if view.inspected and pygame.Rect(layout.inspection).collidepoint(view.cursor):
            description = self.effect_summary(view.inspected)
            for index, slot in enumerate(view.inspected.equipment):
                if slot and pygame.Rect(layout.equipment(index)).collidepoint(view.cursor):
                    item = next(i for i in self.terrain.items if i.identifier == slot.identifier)
                    description = f"{item.name}   {item.description}"
        if description:
            lines = wrap(description, 57)
            s = self.scale
            y = self.height - (104 + len(lines) * 16) * s
            if p.champion.motion and p.champion.motion.casting:
                y -= 28 * s
            if p.recall is not None:
                y -= 50 * s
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
        if p.outcome == "practice":
            message = "Practice complete"
        elif p.outcome:
            message = (
                "Draw" if p.outcome == "draw" else ("Victory" if p.outcome == p.team else "Defeat")
            )
        elif p.respawn is not None:
            message = f"Respawn   {p.respawn:.1f}"
        elif p.champion.motion and p.champion.motion.casting and not view.shopping:
            casting = p.champion.motion.casting
            pos = (self.width / 2, self.height - 111 * self.scale)
            self.bar(pos, 218 * self.scale, 19 * self.scale, casting.progress, (22, 117, 131))
            self.text(f"{casting.name}    {casting.remaining / 20:.2f}s", pos, 16)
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
        if not message and not view.shopping:
            outcomes = {
                "cancel": "Attack canceled",
                "lost_shot": "Target died in flight",
                "lost_target": "Target died before release",
            }
            message = next(
                (
                    outcomes[c.action]
                    for c in reversed(p.recent)
                    if c.action in outcomes and p.tick - c.tick < 12
                ),
                "",
            )
        if message:
            self.message(message, 0.049 if view.shopping else 0.1)

    def combat_text(self, view: View, units: list[Entity], positions: dict[int, Point]) -> None:
        """Reserve bars and bodies first, dropping low-priority chip damage in crowds."""
        scale = self.scale
        blocked = []
        for unit in units:
            x, y = positions[unit.identity]
            width = unit.bar_width * scale
            above = (21 if unit.kind == "champion" else 6) * scale
            blocked.append(pygame.Rect(x - width / 2, y - above, width, above + 8 * scale))
            x, y = view.camera.project(unit.position, unit.lift + unit.size)
            r = unit.size * view.camera.scale(unit.position[1])
            blocked.append(pygame.Rect(x - r, y - r, r * 2, r * 2))
        for number in combat_labels(view):
            if view.scene_pixel(view.camera.project(number.point)):
                self.place_number(view, number, blocked)

    def place_number(self, view: View, number: CombatLabel, blocked: list[pygame.Rect]) -> None:
        """Fit each number close to impact without covering a label or combatant."""
        scale = self.scale
        point, label, color, size, age, personal = number
        offsets: tuple[Point, ...] = (
            (0, -33),
            (23, -16),
            (-23, -16),
            (0, -51),
            (32, -39),
            (-32, -39),
            (0, -69),
            (42, -57),
            (-42, -57),
        )
        if personal:
            offsets += ((45, 0), (-45, 0), (28, 17), (-28, 17), (56, -28), (-56, -28), (0, 31))
        x, y = view.camera.project(point, 90)
        for dx, dy in offsets:
            center = (x + dx * scale, y + (dy - age * 0.85) * scale)
            area = pygame.Rect(0, 0, (len(label) * size * 0.48 + 5) * scale, size * scale)
            area.center = center
            if area.collidelist(blocked) >= 0 or not view.scene_pixel(center):
                continue
            blocked.append(area)
            self.scene_text(label, center, size, color)
            break

    def status(self, view: View, hover: Entity | None) -> None:
        """Compose the normal HUD, modal layer and context-sensitive pointer."""
        for cue in view.player.recent:
            age = view.player.tick - cue.tick
            if cue.action == "gold" and any(
                c.action == "last_hit" and c.tick == cue.tick and c.destination
                for c in view.player.recent
            ):
                continue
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
        self.team(view)
        self.tray(view)
        if view.shopping:
            Storefront(self, view).draw()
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
        if view.champions_only:
            pygame.draw.aacircle(self.image, INK, (x, y), 14 * s, max(2, round(4 * s)))
            pygame.draw.aacircle(self.image, GOLD, (x, y), 14 * s, max(1, round(2 * s)))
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
