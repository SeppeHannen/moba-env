"""Paint the shop from the same layout and inventory quotes used by the controls."""

from textwrap import wrap
from typing import TYPE_CHECKING

import pygame

from .layout import Box, Layout, contains
from .models import GOLD, IVORY
from .shop import FILTERS, Shop, Tile
from .view import View

if TYPE_CHECKING:
    from .hud import Hud

SLATE = (12, 28, 38)
TEAL = (34, 86, 91)
JADE = (111, 240, 197)
MUTED = (140, 162, 173)
BRASS = (148, 121, 72)


class Storefront:
    def __init__(self, hud: "Hud", view: View) -> None:
        """Freeze one set of hit regions for this frame."""
        self.hud: Hud = hud
        self.view: View = view
        self.layout: Layout = Layout(view.camera.display)
        self.shop: Shop = Shop(view.camera.display, hud.terrain, view.player, view.shop)
        self.scale: float = hud.scale

    def button(self, box: Box, label: str, active: bool = False) -> None:
        """Highlight the active filter and any control under the pointer."""
        highlight = contains(box, self.view.cursor)
        rect = self.hud.frame(box, TEAL if active or highlight else SLATE)
        if active:
            pygame.draw.line(
                self.hud.image,
                JADE,
                rect.bottomleft,
                rect.bottomright,
                max(1, round(2 * self.scale)),
            )
        self.hud.text(label, rect.center, 16, JADE if active else GOLD if highlight else IVORY)

    def tile(self, tile: Tile, price: bool = True) -> None:
        """Show remaining gold and selection with the same icon throughout the tree."""
        rect = pygame.Rect(tile.box)
        key = tile.item.identifier
        player = self.view.player
        amount = player.prices[key]
        selected = self.shop.focus == tile.item
        hover = rect.collidepoint(self.view.cursor)
        if hover or selected:
            pygame.draw.rect(self.hud.image, TEAL if hover else (52, 54, 46), rect)
        side = max(1, min(rect.width, rect.height - round((15 if price else 2) * self.scale)))
        icon = self.hud.icons.tile(key, side)
        bounds = icon.get_rect(midtop=(rect.centerx, rect.top + 1))
        self.hud.image.blit(icon, bounds)
        color = JADE if hover else GOLD if selected else BRASS
        pygame.draw.rect(self.hud.image, color, bounds, max(1, round(self.scale)))
        if key in player.items:
            pygame.draw.circle(
                self.hud.image, JADE, (bounds.right - 3, bounds.top + 3), 4 * self.scale
            )
        if price:
            color = MUTED if amount > player.gold else JADE if amount < tile.item.cost else GOLD
            self.hud.text(str(int(amount)), (rect.centerx, rect.bottom - 6 * self.scale), 15, color)

    def label(self, text: str, x: int, y: int, size: int = 16) -> None:
        """Place section titles relative to the shop panel."""
        left, top, _, _ = self.layout.box(x, y, 0, 0)
        self.hud.text(text, (left, top), size, GOLD)

    def draw(self) -> None:
        """Compose navigation, catalog, recipe details, inventory and context help."""
        shop = self.shop
        shade = pygame.Surface(self.hud.image.get_size(), pygame.SRCALPHA)
        shade.fill((2, 9, 16, 130))
        self.hud.image.blit(shade, (0, 0))
        self.hud.frame(shop.bounds)
        for area in [(-219, -434, 357, 321), (144, -454, 194, 344)]:
            self.hud.frame(self.layout.box(*area), (8, 21, 30))
        self.label("ARMORY", -278, -468, 22)
        self.label("STATS", -278, -442)
        self.button(shop.all_items, "All items", not self.view.shop.recommended)
        self.button(shop.recommended, "Recommended", self.view.shop.recommended)
        self.button(shop.clear, "Clear filters")
        self.button(shop.close, "X")
        for key, rect in shop.filters.items():
            self.button(rect, FILTERS[key], key in self.view.shop.filters)
        self.label(f"{len(shop.catalog)} ITEMS     /     LOW TO HIGH", -41, -443, 14)
        for tile in shop.catalog:
            self.tile(tile)
        if not shop.catalog:
            self.label("No matches   ·   Clear filters", -40, -273)
        self.recipe()
        self.inventory()
        self.help()

    def recipe(self) -> None:
        """Connect ingredients and upgrades, including repeated parts and total cost."""
        shop = self.shop
        self.label("BUILDS INTO" if shop.upgrades else "FINAL ITEM", 241, -438)
        for tile in shop.upgrades:
            self.tile(tile, False)
        for parent, child in shop.edges:
            x, y = pygame.Rect(parent).midbottom
            u, v = pygame.Rect(child).midtop
            mid = (y + v) // 2
            pygame.draw.lines(
                self.hud.image,
                BRASS,
                False,
                [(x, y), (x, mid), (u, mid), (u, v)],
                max(1, round(self.scale)),
            )
        for tile in shop.tree:
            self.tile(tile)
        item = shop.focus
        self.label(item.name, 241, -377, 18)
        self.label(f"Full price   {int(item.cost)} G", 241, -182)
        for i, line in enumerate(wrap(item.description, 28)):
            self.label(line, 241, -163 + 14 * i, 14)
        p = self.view.player
        amount = p.prices[item.identifier]
        self.button(shop.buy, f"Purchase    {int(amount)} G", p.can_trade and p.gold >= amount)
        self.label(
            f"{int(p.gold)} GOLD" if p.can_trade else f"{int(p.gold)} G   ·   Away", 222, -468, 18
        )

    def inventory(self) -> None:
        """Keep consumables and the sell target accessible beside owned items."""
        for tile in self.shop.quick:
            self.tile(tile, False)
        for index, (box, item) in enumerate(self.shop.inventory):
            rect = self.hud.frame(box)
            if item:
                self.tile(Tile(item, box), False)
                slot = self.view.player.champion.equipment[index]
                if slot and slot.count > 1:
                    self.hud.text(str(slot.count), rect.bottomright, 16, GOLD)
            else:
                self.hud.text(str(index + 1), rect.center, 15, MUTED)
        item = self.shop.focus
        owned = item.identifier in self.view.player.items
        label = f"Sell  {int(item.cost * self.hud.terrain.refund)} G" if owned else "Sell"
        self.button(self.shop.sell, label, owned and self.view.player.can_trade)

    def help(self) -> None:
        """Identify hovered equipment without covering the recipe or pointer."""
        item = self.shop.hovered(self.view.cursor)
        for box, held in self.shop.inventory:
            if contains(box, self.view.cursor):
                item = held
        self.hud.frame(self.layout.box(-343, -49, 686, 43))
        if item:
            self.label(f"{item.name}    ·    {int(item.cost)} G", 0, -36, 17)
            self.label(item.description, 0, -18, 15)
        else:
            self.label(
                "Left-click to inspect     /     Right-click to buy or sell     /     P to close",
                0,
                -27,
            )
