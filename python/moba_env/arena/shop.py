"""Shared shop navigation, filtering and clickable build paths. Prices come from the game."""

from dataclasses import dataclass, replace

from .camera import Display, Point
from .layout import Box, Layout, contains
from .view import Item, Map, Player, ShopState, Wire

FILTERS = {
    "ad": "Attack damage",
    "attack_speed": "Attack speed",
    "ap": "Ability power",
    "ability_haste": "Ability haste",
    "max_hp": "Health",
    "armor": "Armor",
    "mr": "Magic resist",
    "max_mana": "Mana",
    "mana_regen": "Mana regen",
    "move_speed": "Move speed",
}
# Suggested end goals are shortcuts to inspect a tree. Buying always uses a physical click.
SUGGESTIONS = {
    "mid": ("archmage_staff", "focus_orb", "night_bloom", "frost_lens"),
    "support": ("tide_beacon", "spirit_charm", "focus_orb", "null_mantle"),
    "top": ("bastion_plate", "ash_pike", "ironroot", "null_mantle"),
    "jungle": ("warcleaver", "blood_banner", "tempest_edge", "ash_pike"),
    "bot": ("stormbow", "tempest_edge", "dawn_splitter", "warcleaver"),
}


@dataclass(frozen=True)
class Tile:
    item: Item
    box: Box


def shop_slot(display: Display, index: int) -> Box:
    """Return one catalog cell, in row-major order after filtering."""
    return Layout(display).box(-215 + 59 * (index % 6), -429 + 53 * (index // 6), 55, 51)


class Shop:
    """Lay out one immutable observation for both painting and hit testing."""

    def __init__(self, display: Display, terrain: Map, player: Player, state: ShopState) -> None:
        """Build the visible catalog, links, tree and inventory from one shop state."""
        self.state: ShopState = state
        box = Layout(display).box
        self.bounds: Box = box(-343, -490, 686, 438)
        self.close: Box = box(305, -483, 29, 25)
        self.all_items: Box = box(-214, -482, 99, 29)
        self.recommended: Box = box(-113, -482, 139, 29)
        self.clear: Box = box(29, -482, 103, 29)
        self.filters: dict[str, Box] = {
            key: box(-334, -429 + 31 * i, 112, 28) for i, key in enumerate(FILTERS)
        }
        self.buy: Box = box(155, -100, 174, 34)
        self.sell: Box = box(34, -100, 98, 34)
        by_id = {i.identifier: i for i in terrain.items}
        suggestions = SUGGESTIONS[player.role]
        self.focus: Item = by_id[state.selected or suggestions[0]]
        visible = [
            i
            for i in terrain.items
            if state.filters <= i.stats and (not state.recommended or i.identifier in suggestions)
        ]
        self.catalog: list[Tile] = [
            Tile(item, shop_slot(display, index)) for index, item in enumerate(visible)
        ]
        self.quick: list[Tile] = [
            Tile(by_id[key], box(-334 + 38 * i, -109, 34, 40))
            for i, key in enumerate(("health_potion", "sentry_ward", "boots"))
        ]
        self.inventory: list[tuple[Box, Item | None]] = [
            (box(-212 + 39 * i, -104, 35, 35), by_id[key] if key else None)
            for i, key in enumerate(player.items)
        ]
        upgrades = [item for item in terrain.items if self.focus.identifier in item.components]
        self.upgrades: list[Tile] = [
            Tile(item, box(153 + 36 * i, -421, 33, 33)) for i, item in enumerate(upgrades)
        ]
        self.tree: list[Tile] = []
        self.edges: list[tuple[Box, Box]] = []

        self._layout_recipe(Layout(display), by_id)

    def _layout_recipe(self, layout: Layout, by_id: dict[str, Item]) -> None:
        """Place one tile per required copy and record the connections for drawing."""

        def branch(item: Item, center: float, y: float, span: float) -> Box:
            """Divide the parent's horizontal space evenly among its ingredients."""
            rect = layout.box(center - 21, y, 42, 47)
            self.tree.append(Tile(item, rect))
            for index, key in enumerate(item.components):
                width = span / len(item.components)
                child = branch(by_id[key], center - span / 2 + width * (index + 0.5), y + 61, width)
                self.edges.append((rect, child))
            return rect

        branch(self.focus, 242, -365, 188)

    def hovered(self, cursor: Point) -> Item | None:
        """Return the visible purchase tile under the cursor."""
        return next(
            (
                t.item
                for t in (*self.catalog, *self.quick, *self.tree, *self.upgrades)
                if contains(t.box, cursor)
            ),
            None,
        )

    def click(self, cursor: Point, key: str) -> tuple[ShopState, Wire | None]:
        """Select with left click, trade with right click or an explicit action button."""
        state = self.state
        if key == "mouse1":
            if contains(self.clear, cursor):
                return replace(state, filters=frozenset(), recommended=False), None
            if contains(self.all_items, cursor) or contains(self.recommended, cursor):
                return replace(state, recommended=contains(self.recommended, cursor)), None
            for stat, rect in self.filters.items():
                if contains(rect, cursor):
                    return replace(state, filters=state.filters ^ frozenset([stat])), None
            if contains(self.buy, cursor):
                return state, {"type": "buy", "item": self.focus.identifier}
            if contains(self.sell, cursor):
                return state, {"type": "sell", "item": self.focus.identifier}
        for index, (rect, held) in enumerate(self.inventory, 1):
            if held and (
                key == str(index) or (key in ("mouse1", "mouse3") and contains(rect, cursor))
            ):
                command = {"type": "sell", "item": held.identifier} if key != "mouse1" else None
                return replace(state, selected=held.identifier), command
        item = self.hovered(cursor)
        if item and key in ("mouse1", "mouse3"):
            # A quick purchase leaves the current recipe in place for the next component.
            if key == "mouse3":
                return state, {"type": "buy", "item": item.identifier}
            return replace(state, selected=item.identifier), None
        return state, None
