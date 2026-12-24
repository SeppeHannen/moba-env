"""Load and scale the original indexed portrait and equipment art."""

import json
from pathlib import Path

import pygame

ASSETS = Path(__file__).with_name("assets")


class Icons:
    def __init__(self) -> None:
        """Validate all crops once at the asset boundary."""
        atlas = pygame.image.load(str(ASSETS / "icons.png"))
        positions = json.loads((ASSETS / "icons.json").read_text())
        self.scaled: dict[tuple[str, int], pygame.Surface] = {}
        self.tiles: dict[str, pygame.Surface] = {}
        for name, (x, y) in positions.items():
            self.tiles[name] = atlas.subsurface((x, y, 96, 96))

    def tile(self, name: str, size: int) -> pygame.Surface:
        """Resolve the icon by its named slot or item id."""
        if (name, size) not in self.scaled:
            self.scaled[name, size] = pygame.transform.smoothscale(self.tiles[name], (size, size))
        return self.scaled[name, size]
