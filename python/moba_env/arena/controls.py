"""Screen controls. World coordinates and observed ids stay behind this boundary."""

from dataclasses import dataclass, field
from math import dist
from typing import Literal

from msgspec import Struct

from .camera import Camera, Display, Point
from .layout import Layout, contains
from .nameplates import health_strip
from .shop import Shop
from .view import Entity, Feedback, Map, Player, ShopState, View, Wire

KEYS = frozenset(
    [
        "q",
        "w",
        "e",
        "r",
        "a",
        "s",
        "d",
        "f",
        "b",
        "p",
        "g",
        "t",
        "y",
        "h",
        "1",
        "2",
        "3",
        "4",
        "5",
        "6",
        "ctrl",
        "shift",
        "`",
        "cancel",
        "leave",
        "tab",
        "space",
        "up",
        "down",
        "left",
        "right",
        "mouse1",
        "mouse3",
        "zoomin",
        "zoomout",
    ]
)


class Input(Struct, frozen=True, forbid_unknown_fields=True):
    event: Literal["cursor", "down", "up"]
    key: str = ""
    pixel: Point | None = None

    def __post_init__(self) -> None:
        """Reject unknown actions before they can reach the game."""
        if self.event == "cursor" and self.pixel is not None and not self.key:
            return
        if self.event in ("down", "up") and self.pixel is None and self.key in KEYS:
            return
        raise ValueError("Expected cursor coordinates or a supported key transition")


Inputs = tuple[Input, ...]


def tap(key: str) -> Inputs:
    """Press and release a control in order."""
    return Input("down", key), Input("up", key)


def aim(pixel: Point, key: str) -> Inputs:
    """Place the cursor before pressing a key or button."""
    return Input("cursor", pixel=pixel), *tap(key)


def body_hit(view: View, unit: Entity) -> tuple[float, float, float]:
    """Return cursor distance to the body axis, solid radius and extra reach in pixels."""
    camera = view.camera
    scale = camera.display.height / 540
    size = unit.size
    if unit.kind == "champion":
        # The rig is about three model units high. Project through the head and
        # measure width at shoulder height, where perspective magnifies the body.
        height = unit.lift + size * 2.7
        radius = size * 1.1 * camera.scale(unit.position[1], unit.lift + size * 1.35)
        padding = max(12 * scale, radius * 0.55)
    else:
        height = unit.lift + size * 1.65
        radius = max(4.0, size * camera.scale(unit.position[1]))
        padding = 6 * scale
    return camera.pick_distance(unit.position, height, view.cursor), radius, padding


def pick(
    view: View, friendly: bool = False, *, kinds: tuple[str, ...] = (), exclude_self: bool = False
) -> Entity | None:
    """Choose the nearer body axis or top strip center before names and padded rims."""
    if not view.scene_pixel(view.cursor):
        return None
    if view.champions_only and (not kinds or "champion" in kinds):
        kinds = ("champion",)
    scale = view.camera.display.height / 540
    bars = view.bar_positions()
    hits = []
    strip = None
    for unit in reversed(view.bar_units):
        if (unit.team == view.player.team) != friendly:
            continue
        if kinds and unit.kind not in kinds:
            continue
        if exclude_self and unit.identity == view.player.champion.identity:
            continue
        distance, radius, padding = body_hit(view, unit)
        x, y = bars[unit.identity]
        dx, dy = abs(view.cursor[0] - x), view.cursor[1] - y
        if strip is None and contains(health_strip(unit, (x, y), scale), view.cursor):
            strip = unit
        if distance <= radius:
            hits.append((0, distance, unit.identity, unit))
        elif (
            dx <= unit.bar_width * scale / 2
            and -(18 if unit.kind == "champion" else 4) * scale <= dy <= 4 * scale
        ):
            hits.append((1, dx, unit.identity, unit))
        elif distance <= radius + padding:
            hits.append((2, distance - radius, unit.identity, unit))
    if not hits:
        return strip
    priority, distance, _, target = min(hits)
    if strip is not None and (priority > 0 or dist(view.cursor, bars[strip.identity]) <= distance):
        return strip
    return target


def spell_target(view: View, targeting: str) -> Entity | None:
    """Filter candidates before ranking so the preview and quick cast agree."""
    if targeting == "smite":
        return pick(view, kinds=("minion", "monster"))
    if targeting == "enemy_unit":
        return pick(view, kinds=("champion", "minion", "monster"))
    if targeting == "enemy_champion":
        return pick(view, kinds=("champion",))
    if targeting not in ("ally_champion", "other_ally_champion"):
        raise ValueError(f"Expected a unit-targeted spell, got {targeting}")
    return pick(
        view,
        friendly=True,
        kinds=("champion",),
        exclude_self=targeting == "other_ally_champion",
    )


def hover_target(view: View) -> Entity | None:
    """Use the same side and body as the pending targeted cast or basic attack."""
    if view.preview in ("q", "w", "e", "r"):
        ability = next(a for a in view.player.abilities if a.slot.lower() == view.preview)
        if ability.targeting not in ("point", "self_cast"):
            return spell_target(view, ability.targeting)
    if view.preview == "f" and view.player.spell == "smite":
        return spell_target(view, "smite")
    return pick(view) or pick(view, friendly=True)


def cast(view: View, key: str, ground: Point) -> Wire | None:
    """Translate a quick cast according to the ability's declared targeting mode."""
    slot = key.upper()
    if "ctrl" in view.held:
        return {"type": "level_up", "ability": slot}
    ability = next(a for a in view.player.abilities if a.slot == slot)
    command: Wire = {"type": "cast", "ability": slot}
    if ability.targeting == "point":
        command["point"] = ground
    elif ability.targeting != "self_cast":
        target = spell_target(view, ability.targeting)
        if target is None:
            return None
        command["unit"] = target.identity
    return command


def ground_command(view: View, key: str, ground: Point) -> Wire | None:
    """Translate a world click or aimed hotkey into a single mechanical action."""
    if key == "mouse3":
        target = pick(view)
        return (
            {"type": "attack_unit", "target": target.identity}
            if target
            else {"type": "move_to", "point": ground}
        )
    if key in ("q", "w", "e", "r"):
        return cast(view, key, ground)
    if key == "f":
        if view.player.spell == "heal":
            return {"type": "heal"}
        target = spell_target(view, "smite")
        return {"type": "smite", "target": target.identity} if target else None
    if key in ("a", "d"):
        return {"type": "attack_move" if key == "a" else "flash", "point": ground}
    if key in ("t", "y"):
        return {
            "type": "place_ward",
            "kind": "stealth" if key == "t" else "sentry",
            "point": ground,
        }
    if key == "g":
        return {"type": "ping", "kind": "danger", "point": ground}
    return None


@dataclass
class Controls:
    display: Display
    cursor: Point
    center: Point | None = None
    zoom: float = 1.0
    held: set[str] = field(default_factory=set)
    shopping: bool = False
    shop_state: ShopState = field(default_factory=ShopState)
    selected: int | None = None
    edge: Point = (0.0, 0.0)
    last: Feedback | None = None
    preview: str | None = None

    def acknowledge(self, player: Player, command: Wire, reason: str | None) -> None:
        """Keep the original click and result even if the pointer moves next tick."""
        self.last = Feedback(
            player.tick,
            command["type"],
            self.cursor,
            command.get("point"),
            command.get("target", command.get("unit")),
            reason,
        )

    def view(self, player: Player) -> View:
        """Freeze camera and input state together with this tick's observation."""
        camera = Camera(self.display, self.center or player.champion.position, self.zoom)
        return View(
            player,
            camera,
            self.cursor,
            self.shopping,
            self.center is None,
            frozenset(self.held),
            self.last.rejection
            if self.last and self.last.rejection and player.tick - self.last.tick < 20
            else "",
            self.last,
            self.preview,
            self.selected,
            self.shop_state,
        )

    @property
    def panning(self) -> bool:
        """Continue scrolling each tick until the pointer leaves the rim or keys lift."""
        return (
            not self.shopping
            and "space" not in self.held
            and "tab" not in self.held
            and (
                self.edge != (0, 0) or bool(self.held.intersection(("left", "right", "up", "down")))
            )
        )

    def pan(self, player: Player, size: float) -> None:
        """Move a detached camera from arrow keys or a stationary edge cursor."""
        x, y = self.center or player.champion.position
        dx = ("right" in self.held) - ("left" in self.held) or self.edge[0]
        dy = ("up" in self.held) - ("down" in self.held) or self.edge[1]
        speed = 90 / self.zoom
        self.center = (min(size, max(0.0, x + dx * speed)), min(size, max(0.0, y + dy * speed)))

    def apply(self, event: Input, player: Player, terrain: Map) -> Wire | None:
        """Update physical controls and return any action caused by a new press."""
        if event.pixel is not None:
            self.cursor = event.pixel
            x, y = event.pixel
            margin = max(2.0, self.display.height / 90)
            self.edge = (
                (x >= self.display.width - margin) - (x < margin),
                (y < margin) - (y >= self.display.height - margin),
            )
            return None
        key = event.key
        if event.event == "up":
            self.held.discard(key)
            if self.preview == key:
                self.preview = None
                return self.pointer(key, player, terrain)
            return None
        if key in ("cancel", "leave", "space", "p"):
            self.edge = (0, 0)
        if key == "leave":
            return None
        if key == "cancel":
            self.held.clear()
            self.preview = None
            return None
        if key in self.held:
            return None
        self.held.add(key)
        if (
            key in ("q", "w", "e", "r")
            and "shift" in self.held
            and "ctrl" not in self.held
            and not self.shopping
        ):
            self.preview = key
            return None
        if key == "mouse3" and self.preview:
            self.preview = None
            return None
        if key == "space":
            self.center = None
        elif key in ("zoomin", "zoomout"):
            self.zoom = min(1.65, max(0.7, self.zoom * (1.12 if key == "zoomin" else 1 / 1.12)))
        elif key == "p":
            self.preview = None
            self.shopping = not self.shopping
        elif self.shopping:
            return self.shop(key, player, terrain)
        elif key.isdigit():
            return self.activate(player.items[int(key) - 1])
        elif key in ("b", "s", "h"):
            return {"type": {"b": "recall", "s": "hold", "h": "use_potion"}[key]}
        elif key not in ("ctrl", "shift", "`", "left", "right", "up", "down"):
            return self.pointer(key, player, terrain)
        return None

    def shop(self, key: str, player: Player, terrain: Map) -> Wire | None:
        """Handle the modal shop before any battlefield clicks."""
        shop = Shop(self.display, terrain, player, self.shop_state)
        if key == "mouse1" and contains(shop.close, self.cursor):
            self.shopping = False
            return None
        self.shop_state, command = shop.click(self.cursor, key)
        return command

    def activate(self, item: str | None) -> Wire | None:
        """Use a potion or start aiming a sentry from its inventory slot."""
        if item == "health_potion":
            return {"type": "use_potion"}
        if item == "sentry_ward":
            self.preview = "y"
        return None

    def interface(self, player: Player) -> Wire | None:
        """Use the same commands for clickable rank, skill and inventory controls."""
        layout = Layout(self.display)
        if contains(layout.shop, self.cursor):
            self.preview = None
            self.shopping = True
        for index, key in enumerate(("q", "w", "e", "r", "d", "f")):
            if (
                index < 4
                and contains(layout.upgrade(index), self.cursor)
                and player.can_upgrade(player.abilities[index])
            ):
                return {"type": "level_up", "ability": key.upper()}
            if contains(layout.skill(index), self.cursor):
                if (index < 4 and player.abilities[index].targeting == "self_cast") or (
                    index == 5 and player.spell == "heal"
                ):
                    return ground_command(self.view(player), key, player.champion.position)
                self.preview = key
        for index, item in enumerate(player.items):
            if contains(layout.item(index), self.cursor):
                return self.activate(item)
        for index, ally in enumerate(
            u
            for u in player.entities
            if u.kind == "champion" and u.team == player.team and u.seat != player.seat
        ):
            if contains(layout.ally(index), self.cursor):
                self.center = ally.position
        return None

    def pointer(self, key: str, player: Player, terrain: Map) -> Wire | None:
        """Give the minimap priority over scene picking."""
        view = self.view(player)
        destination = self.display.map_click(self.cursor, terrain.size)
        if destination is not None:
            if key == "mouse1":
                self.center = destination
            if key == "mouse3":
                return {"type": "move_to", "point": destination}
        if key == "mouse1" and not view.scene_pixel(self.cursor):
            return self.interface(player)
        if key == "mouse1" and not self.preview:
            target = hover_target(view)
            self.selected = target.identity if target else None
            return None
        if key == "mouse1" and self.preview:
            key = self.preview
            self.preview = None
        if key in ("mouse3", "a") and not destination and not view.scene_pixel(self.cursor):
            return None
        point = destination or view.camera.ground(self.cursor)
        ground = (min(terrain.size, max(0.0, point[0])), min(terrain.size, max(0.0, point[1])))
        command = ground_command(view, key, ground)
        if command is None and key in ("q", "w", "e", "r", "f"):
            self.acknowledge(player, {"type": "cast"}, "invalid_target")
        return command
