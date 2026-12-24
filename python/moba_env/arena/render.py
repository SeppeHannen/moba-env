"""One perspective renderer for both offscreen observations and window blits."""

import pygame

from .camera import Display
from .hud import Hud
from .landscape import Landscape, fog
from .models import TEAMS, Mesh, ring
from .view import Map, View


class Renderer:
    def __init__(self, terrain: Map, display: Display, visual_seed: int) -> None:
        """Allocate a private CPU surface without creating a window."""
        self.image = pygame.Surface(display.size)
        self.landscape = Landscape(terrain, visual_seed)
        self.hud = Hud(self.image, terrain)

    def draw(self, view: View, visibility: list[bool]) -> bytes:
        """Return packed top-to-bottom RGB8 pixels including the player HUD."""
        self.landscape.ground(self.image, view.camera, view.player.tick / 20)
        fog(self.image, visibility)
        self.draw_effects(view)
        self.draw_units(view)
        self.hud.status(view)
        return pygame.image.tobytes(self.image, "RGB")

    def draw_effects(self, view: View) -> None:
        """Project visible spell footprints, pings and flying projectiles."""
        camera = view.camera
        for effect in view.player.effects:
            color = TEAMS[effect.team]
            if effect.kind == "projectile":
                model = Mesh(self.image, camera, effect.position, effect.radius, 65.0, 1.35)
                model.segment(-1.0, 0.0, 0.0, 1.4, color)
                model.segment(0.0, 1.0, 1.4, 0.0, color)
            else:
                outline = effect.outline or ring(effect.position, effect.radius, 28)
                pygame.draw.lines(self.image, color, True, [camera.project(p) for p in outline], 3)

    def draw_units(self, view: View) -> None:
        """Paint units far to near and anchor status bars after all geometry."""
        camera = view.camera
        units = sorted(
            (
                u
                for u in view.player.entities
                if u.health > 0 and camera.display.contains(camera.project(u.position))
            ),
            key=lambda u: -u.position[1],
        )
        for unit in units:
            feet = [camera.project(p) for p in ring(unit.position, unit.size, 12)]
            pygame.draw.polygon(self.image, (39, 61, 65), feet)
            if unit.dashing or "shield" in unit.statuses:
                pygame.draw.lines(
                    self.image,
                    (220, 244, 255),
                    True,
                    [camera.project(p, 45) for p in ring(unit.position, unit.size * 1.55, 18)],
                    2,
                )
            if unit.identity == view.player.champion.identity:
                pygame.draw.lines(self.image, (126, 245, 189), True, feet, 2)
            model = Mesh(
                self.image, camera, unit.position, unit.size, unit.lift, self.landscape.light
            )
            model.draw_unit(unit, (view.player.tick + unit.identity % 37) / 20)
        positions = view.bar_positions()
        for unit in units:
            self.hud.label(view, unit, positions[unit.identity])
