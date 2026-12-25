"""Seat-visible anticipation, impact and interaction feedback in the RGB image."""

from math import cos, dist, sin, tau

import pygame

from .camera import Camera, Point
from .models import GOLD, IVORY, TEAMS, Color, ring, shade
from .projectiles import draw_shot, project
from .spells import SPELLS
from .view import Cue, Effect, Entity, Footprint, Map, View

MINT = (108, 255, 161)
CORAL = (255, 104, 75)


def arc_points(start: Point, end: Point, width: float) -> list[Point]:
    """Bound a straight skill shot in world coordinates."""
    scale = width * 0.5 / max(0.01, dist(start, end))
    dx, dy = (end[1] - start[1]) * scale, (start[0] - end[0]) * scale
    return [
        (x + dx * k, y + dy * k) for (x, y), k in ((start, 1), (end, 1), (end, -1), (start, -1))
    ]


def preview_shape(shape: Footprint, start: Point, target: Point) -> list[Point]:
    """Clamp the preview to the skill's declared extent."""
    d = max(0.001, dist(start, target))
    reach = shape.reach if shape.width else min(d, shape.reach)
    end = (
        start[0] + (target[0] - start[0]) * reach / d,
        start[1] + (target[1] - start[1]) * reach / d,
    )
    if shape.width:
        return arc_points(start, end, shape.width)
    if shape.radius:
        return ring(end, shape.radius, 40)
    return [start, end]


class Effects:
    def __init__(self, image: pygame.Surface, terrain: Map, seed: int) -> None:
        """Draw only from the public view supplied on each call."""
        self.image = image
        self.shapes = terrain.shapes
        self.rotation = seed % 360 * tau / 360
        self.scale = image.get_height() / 540
        self.glow = pygame.Surface(image.get_size())
        self.lights: dict[tuple[int, Color], pygame.Surface] = {}

    def draw(self, view: View, units: list[Entity]) -> None:
        """Layer wind-ups, actual flying objects, impacts and personal commands."""
        self.glow.fill("black")
        for unit in units:
            self.status(view, unit)
        for event in view.player.recent:
            age = view.player.tick - event.tick
            if age < 15 and view.camera.display.contains(view.camera.project(event.origin)):
                self.burst(view, event, age)
        self.flights(view)
        self.orders(view)
        self.image.blit(self.glow, (0, 0), special_flags=pygame.BLEND_RGB_ADD)

    def halo(self, p: Point, r: float, color: Color) -> None:
        """Add a soft falloff confined to a visible source."""
        radius = max(1, round(2 * r))
        key = (radius, color)
        if key not in self.lights:
            light = pygame.Surface((2 * radius + 1, 2 * radius + 1))
            for size in range(radius, 0, -1):
                strength = 0.38 * (1 - (size - 1) / radius) ** 2
                pygame.draw.circle(light, shade(color, strength), (radius, radius), size)
            self.lights[key] = light
        self.glow.blit(
            self.lights[key],
            (round(p[0]) - radius, round(p[1]) - radius),
            special_flags=pygame.BLEND_RGB_MAX,
        )

    def outline(self, camera: Camera, points: list[Point], color: Color, width: int = 2) -> None:
        """Project the actual ground footprint through the picking camera."""
        pygame.draw.lines(
            self.image,
            color,
            len(points) > 2,
            [camera.project(p) for p in points],
            max(1, round(width * self.scale)),
        )

    def status(self, view: View, u: Entity) -> None:
        """Anchor ongoing states to the feet and lift only the affected body."""
        c = view.camera
        base = c.project(u.position)
        center = c.project(u.position, u.lift + u.size * 1.25)
        radius = max(4, u.size * c.scale(u.position[1]))
        tick = view.player.tick
        if u.identity == view.player.champion.identity:
            self.outline(c, ring(u.position, u.size * 1.26, 32), MINT)
        if u.identity == view.selected:
            self.outline(c, ring(u.position, u.size * 1.45, 28), GOLD)
        if u.motion and u.motion.aim:
            to = c.project(u.motion.aim, 54)
            if u.winding_up or u.kind in ("tower", "core_tower"):
                self.anticipation(view, u, center, to, u.motion.windup)
        if u.motion:
            if u.motion.boosted:
                self.outline(c, ring(u.position, u.size * 1.35, 12), (209, 124, 255))
            if u.motion.resetting:
                self.outline(c, ring(u.position, u.size * 1.5, 6), IVORY)
            if u.motion.recalling:
                self.outline(
                    c,
                    ring(u.position, u.size * (1.55 + 0.18 * sin(tick * 0.32)), 32),
                    (76, 227, 255),
                )
                pygame.draw.line(
                    self.glow,
                    (22, 57, 79),
                    base,
                    c.project(u.position, 470),
                    max(2, round(radius * 0.8)),
                )
        if u.lift:
            pygame.draw.line(self.glow, (88, 155, 202), base, center, 5)
            self.outline(c, ring(u.position, u.size, 18), IVORY)
        if u.motion and u.motion.shield:
            pygame.draw.circle(self.image, (136, 225, 255), center, radius * 1.58, 2)
            self.halo(center, radius, (37, 118, 167))
        for i, status in enumerate(u.statuses):
            angle = tick * 0.22 + i * 1.9
            color = {
                "mods": GOLD,
                "burn": CORAL,
                "heal_over_time": MINT,
                "root": (155, 226, 109),
                "stun": GOLD,
                "slow": (146, 218, 250),
                "revealed": IVORY,
                "empowered_attack": GOLD,
                "fury_buff": CORAL,
                "haste_buff": (65, 145, 255),
                "titan_blessing": (204, 126, 255),
            }.get(status)
            if color:
                p = (center[0] + radius * 1.26 * cos(angle), center[1] + sin(angle) * radius * 0.6)
                self.halo(p, radius * 0.45, color)
                pygame.draw.circle(self.image, color, p, max(2, self.scale * 2))

    def anticipation(
        self, view: View, unit: Entity, start: Point, end: Point, progress: float
    ) -> None:
        """Aim a traveling chevron at the currently visible target during preparation."""
        own = unit.identity == view.player.champion.identity
        color = GOLD if own else TEAMS[unit.team]
        dark = shade(color, 0.24)
        length = max(1.0, dist(start, end))
        dx, dy = (end[0] - start[0]) / length, (end[1] - start[1]) / length
        width = self.scale * (4 if own else 3)
        pygame.draw.line(self.image, dark, start, end, max(2, round(self.scale * 2)))
        pygame.draw.aaline(self.image, color, start, end)
        distance = length * (0.23 + 0.46 * min(1.0, progress))
        x, y = start[0] + distance * dx, start[1] + distance * dy
        arrow = [
            (x + width * dx, y + width * dy),
            (x - width * (dx + dy), y + width * (dx - dy)),
            (x + width * (dy - dx), y - width * (dx + dy)),
        ]
        pygame.draw.polygon(self.image, IVORY if own else color, arrow)
        self.halo(start, (2 + progress * 4) * self.scale, color)
        pygame.draw.circle(self.image, dark, end, 6 * self.scale, 2)
        pygame.draw.circle(self.image, color, end, 5 * self.scale, 1)

    def shot(self, view: View, effect: Effect, owner: Entity | None, victim: Entity | None) -> None:
        """Draw a tapered wake in projected flight direction with an illuminated nose."""
        camera = view.camera
        own = effect.owner == view.player.champion.identity
        color = GOLD if own else TEAMS[effect.team]
        flight = project(view, effect, owner)
        if victim:
            self.outline(camera, ring(victim.position, victim.size * 1.14, 24), color, 1)
        tint = SPELLS[effect.spell].tint if effect.spell else color
        self.halo(flight.head, flight.radius * 1.45, tint)
        draw_shot(self.image, flight, effect, owner, color)

    def flights(self, view: View) -> None:
        """Draw directionally aligned shots, warnings and persistent zones."""
        c = view.camera
        actors = {u.identity: u for u in view.player.entities}
        for effect in view.player.effects:
            color = TEAMS[effect.team]
            if effect.kind == "projectile":
                owner = actors.get(effect.owner) if effect.owner is not None else None
                victim = actors.get(effect.target) if effect.target is not None else None
                self.shot(view, effect, owner, victim)
            else:
                outline = list(effect.outline) or ring(effect.position, effect.radius, 44)
                tint = SPELLS[effect.spell].tint if effect.spell else color
                self.outline(c, outline, color)
                points = [c.project(p) for p in outline]
                pygame.draw.aalines(self.image, tint, True, points)
                pygame.draw.polygon(self.glow, shade(tint, 0.14), points)
                if effect.radius and effect.spell:
                    self.zone_rim(view, effect, tint)
                if effect.starts > view.player.tick:
                    self.outline(
                        c,
                        ring(
                            effect.position,
                            effect.radius
                            * (1.0 - min(1.0, (effect.starts - view.player.tick) / 20)),
                            40,
                        ),
                        IVORY,
                    )

    def zone_rim(self, view: View, effect: Effect, color: Color) -> None:
        """Animate only the inner perimeter so units at the center remain legible."""
        phase = view.player.tick * 0.04
        path = ring(effect.position, effect.radius * 0.91, 64, phase)
        for start in range(0, 64, 16):
            arc = [view.camera.project(p) for p in path[start : start + 10]]
            pygame.draw.aalines(self.image, color, False, arc)
            self.halo(arc[-1], 4 * self.scale, color)
            pygame.draw.aacircle(self.image, IVORY, arc[-1], max(1, 2 * self.scale))

    def burst(self, view: View, event: Cue, age: int) -> None:
        """Show confirmed impacts separately from the caster's visible gesture."""
        c = view.camera
        p = c.project(event.origin, 73)
        target = c.project(event.destination, 72) if event.destination else p
        progress = age / 15
        if event.action == "absorb" and age < 7:
            pygame.draw.circle(self.image, (157, 235, 255), p, (13 + age * 2) * self.scale, 2)
            self.halo(p, 9 * self.scale, (70, 160, 220))
        elif event.action == "empowered" and event.destination and age < 6:
            self.rune(target, (9 + age * 4) * self.scale, "hammer", GOLD, age / 6)
        elif event.action == "release" and age < 4:
            self.halo(p, self.scale * (9 - age), TEAMS[event.team])
        elif event.action == "strike" and event.destination and age < 4:
            # A broad slash at contact contracts into the struck unit.
            color = TEAMS[event.team]
            x, y = target
            dx, dy = x - p[0], y - p[1]
            sweep = [
                (x - dx * f - dy * w, y - dy * f + dx * w)
                for f, w in ((0.8, 0.34), (0.25, 0.21), (0, 0), (0.09, -0.24), (0.22, 0.015))
            ]
            pygame.draw.polygon(self.image, color, sweep)
            pygame.draw.aalines(self.image, IVORY, False, sweep[:4])
            if event.kind == "champion":
                self.contact_arc(p, target, color, age, event.body == "thorn")
            self.halo(target, (8 - age) * self.scale, GOLD)
        elif event.action in ("impact", "damage", "heal", "shield_end", "death", "level", "spawn"):
            if age > 6:
                return
            color = {
                "impact": GOLD,
                "damage": CORAL,
                "heal": MINT,
                "death": IVORY,
                "shield_end": (139, 223, 255),
                "level": GOLD,
                "spawn": MINT,
            }[event.action]
            self.halo(p, 12 * self.scale * (1 - age / 8), color)
            if event.action == "damage":
                # A contact spark already marks the projectile. HP loss gets just a pulse.
                return
            for i in range(5):
                a = tau * i / 5 + self.rotation + event.actor % 7
                d = self.scale * (4 + age * 2.7)
                pygame.draw.aaline(
                    self.image,
                    color,
                    (p[0] + cos(a) * d * 0.55, p[1] + sin(a) * d * 0.55),
                    (p[0] + cos(a) * d, p[1] + sin(a) * d),
                )
        elif event.action in SPELLS:
            style = SPELLS[event.action]
            if event.counterpart and style.motif in ("fang", "eye"):
                pursued = next(
                    (u for u in view.player.entities if u.identity == event.counterpart), None
                )
                if pursued:
                    target = c.project(pursued.position, pursued.lift + 72)
            self.halo(p, 18 * self.scale * (1 - progress), style.tint)
            if style.motif in (
                "blink",
                "spark",
                "rush",
                "spin",
                "fang",
                "eye",
                "claw",
                "cross",
                "shield",
                "blade",
            ):
                pygame.draw.line(
                    self.glow,
                    shade(style.tint, 0.45 * (1 - progress)),
                    p,
                    target,
                    max(1, int(8 * (1 - progress))),
                )
            if style.motif in ("arrow", "bolt", "chains", "rush", "spin", "fang", "eye"):
                target = p
            elif style.motif == "volley" and event.destination:
                self.outline(
                    c,
                    preview_shape(self.shapes[event.action], event.origin, event.destination),
                    style.tint,
                )
            radius = (8 + progress * 24) * self.scale
            self.rune(target, radius, style.motif, style.tint, progress)

    def contact_arc(
        self, origin: Point, target: Point, color: Color, age: int, claws: bool
    ) -> None:
        """Sweep a hammer crescent or three short claw trails across actual contact."""
        length = max(1.0, dist(origin, target))
        dx, dy = (target[0] - origin[0]) / length, (target[1] - origin[1]) / length
        for offset in (-5, 0, 5) if claws else (0,):
            path = []
            for index in range(13):
                angle = (index - 6) * 0.18
                along = (offset + 9 * (cos(angle) - 1) - age * 1.3) * self.scale
                across = (15 - age * 2) * sin(angle) * self.scale
                path.append(
                    (target[0] + dx * along - dy * across, target[1] + dy * along + dx * across)
                )
            pygame.draw.lines(self.image, color, False, path, max(1, round(self.scale * (4 - age))))
            pygame.draw.aalines(self.image, IVORY, False, path)

    def rune(self, p: Point, r: float, motif: str, color: Color, t: float) -> None:
        """Trace a family of rotating radial glyphs with a fading outer arc."""
        x, y = p
        n = {
            "plates": 6,
            "hammer": 4,
            "rift": 8,
            "stars": 5,
            "lotus": 7,
            "claw": 3,
            "thorn": 11,
            "spark": 4,
            "chains": 8,
            "orbit": 3,
            "volley": 5,
            "heart": 6,
        }.get(motif, 4)
        width = max(1, int(3 * self.scale * (1.0 - t)))
        for i in range(n):
            angle = tau * (i / n + t * 0.33)
            center = (x + r * cos(angle), y + r * 0.78 * sin(angle))
            end = (x + r * 0.62 * cos(angle + 0.28), y + r * 0.49 * sin(angle + 0.28))
            pygame.draw.line(self.image, color, center, end, width)
            self.halo(center, 5 * self.scale * (1.0 - t), color)
        # A core motif survives even when the surrounding sparks overlap.
        if motif in ("stars", "spark", "focus", "bolt", "blade", "arrow", "volley"):
            points = [
                (
                    x + cos(i * tau / 8) * r * (0.69 if i % 2 == 0 else 0.19),
                    y + sin(i * tau / 8) * r * (0.77 if i % 2 == 0 else 0.19),
                )
                for i in range(8)
            ]
            pygame.draw.aalines(self.image, color, True, points)
        elif motif in ("rift", "hammer", "rush", "claw", "fang", "thorn"):
            for side in (-1, 1):
                pygame.draw.lines(
                    self.image,
                    color,
                    False,
                    [
                        (x + side * r * 0.77, y - r * 0.35),
                        (x + side * r * 0.34, y + r * 0.24),
                        (x, y + r * 0.51),
                    ],
                    width,
                )
        elif motif in ("chains", "blink", "spin", "shield", "plates", "orbit", "eye"):
            pygame.draw.ellipse(self.image, color, (x - r, y - r * 0.48, r * 2, r * 0.96), width)
        if motif in ("cross", "heart", "lotus"):
            pygame.draw.line(self.image, color, (x - r / 2, y), (x + r / 2, y), 4)
            pygame.draw.line(self.image, color, (x, y - r / 2), (x, y + r / 2), 4)
        if motif in ("plates", "shield", "orbit", "eye", "focus", "blink"):
            pygame.draw.aacircle(self.image, color, p, r, width)

    def orders(self, view: View) -> None:
        """Make cursor intent, rejection and the executed destination distinguishable."""
        c = view.camera
        player = view.player
        if view.preview in ("q", "w", "e", "r"):
            ability = next(a for a in player.abilities if a.slot == view.preview.upper())
            start = player.champion.position
            self.outline(c, ring(start, ability.reach, 52), IVORY, 1)
            shape = preview_shape(
                self.shapes[ability.name],
                start,
                start if ability.targeting == "self_cast" else c.ground(view.cursor),
            )
            self.outline(c, shape, SPELLS[ability.name].tint)
        order = view.last
        if not order or player.tick - order.tick > 11:
            return
        age = player.tick - order.tick
        target = next((u for u in player.entities if u.identity == order.target), None)
        location = target.position if target else order.destination
        x, y = c.project(location) if location and not order.rejection else order.pixel
        color = CORAL if order.rejection or order.action in ("attack_unit", "attack_move") else MINT
        r = (16 - age) * self.scale
        if order.rejection:
            for d in (-1, 1):
                pygame.draw.line(self.image, CORAL, (x - d * r, y - r), (x + d * r, y + r), 3)
            return
        if target:
            self.outline(c, ring(target.position, target.size * 1.32, 28), color)
        for i in range(4):
            a = tau * i / 4
            pts = [
                (x + cos(a + k) * r * f, y + sin(a + k) * r * f * 0.81)
                for k, f in ((-0.29, 1.52), (0, 1), (0.29, 1.52))
            ]
            pygame.draw.lines(self.image, color, False, pts, max(2, int(3 * self.scale)))
