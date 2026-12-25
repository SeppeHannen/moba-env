"""One perspective renderer for both offscreen observations and window blits."""

import pygame

from .camera import Display
from .controls import hover_target
from .effects import Effects
from .hud import Hud
from .view import Map, View
from .world import World


class Renderer:
    def __init__(self, terrain: Map, display: Display, visual_seed: int) -> None:
        """Allocate the shared scene and the player interface."""
        self.world = World(terrain, display, visual_seed)
        self.image = pygame.Surface(display.size)
        self.effects = Effects(self.image, terrain, visual_seed)
        self.hud = Hud(self.image, terrain)

    def draw(self, view: View, visibility: list[bool], fraction: float = 0.0) -> bytes:
        """Render the seat view, effects, and interface in screen order."""
        self.world.fraction = fraction
        camera = view.camera
        units = [
            u
            for u in view.player.entities
            if u.health > 0 and camera.display.contains(camera.project(u.position))
        ]
        hover = hover_target(view)
        self.image.blit(self.world.draw(view, visibility, units, hover), (0, 0))
        self.effects.draw(view, units)
        positions = view.bar_positions()
        for unit in units:
            self.hud.label(view, unit, positions[unit.identity])
        if not view.shopping and "tab" not in view.held:
            self.hud.combat_text(view, units, positions)
        self.hud.status(view, hover)
        return pygame.image.tobytes(self.image, "RGB")
