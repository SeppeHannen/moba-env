"""Screen controls. World coordinates and observed ids stay behind this boundary."""

from dataclasses import dataclass, field
from typing import Literal

from msgspec import Struct

from .camera import Camera, Display, Point
from .layout import Layout, contains
from .view import Entity, Feedback, Map, Player, View, Wire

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
        "cancel",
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


def shop_slot(display: Display, index: int) -> tuple[int, int, int, int]:
    """Return a shop tile in display coordinates for drawing and hit testing."""
    w, h = display.size
    return (
        int(w * (0.08 + 0.28 * (index % 3))),
        int(h * (0.16 + 0.115 * (index // 3))),
        int(w * 0.27),
        int(h * 0.103),
    )


def pick(view: View, friendly: bool = False) -> Entity | None:
    """Resolve overlapping silhouettes by closest projected body and stable id."""
    if not view.scene_pixel(view.cursor):
        return None
    camera = view.camera
    hits = []
    for unit in view.player.entities:
        if (unit.team == view.player.team) != friendly or not view.on_screen(unit):
            continue
        distance = camera.pick_distance(unit.position, unit.lift + unit.size * 1.65, view.cursor)
        if distance <= max(4.0, unit.size * camera.scale(unit.position[1])):
            hits.append((distance, unit.identity, unit))
    return min(hits)[2] if hits else None


def hover_target(view: View) -> Entity | None:
    """Use the same side and body as the pending targeted cast or basic attack."""
    if view.preview in ("q", "w", "e", "r"):
        ability = next(a for a in view.player.abilities if a.slot.lower() == view.preview)
        if "ally" in ability.targeting:
            return pick(view, True)
        if "enemy" in ability.targeting:
            return pick(view)
    return pick(view) or pick(view, True)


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
        target = pick(view, "ally" in ability.targeting)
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
        target = pick(view)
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
        )

    def pan(self, player: Player, size: float) -> None:
        """Move a detached camera while an arrow key stays down."""
        x, y = self.center or player.champion.position
        dx = ("right" in self.held) - ("left" in self.held)
        dy = ("up" in self.held) - ("down" in self.held)
        speed = 90 / self.zoom
        self.center = (min(size, max(0.0, x + dx * speed)), min(size, max(0.0, y + dy * speed)))

    def apply(self, event: Input, player: Player, terrain: Map) -> Wire | None:
        """Update physical controls and return any action caused by a new press."""
        if event.pixel is not None:
            self.cursor = event.pixel
            return None
        key = event.key
        if event.event == "up":
            self.held.discard(key)
            if self.preview == key:
                self.preview = None
                return self.pointer(key, player, terrain)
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
        elif key in ("b", "s", "h"):
            return {"type": {"b": "recall", "s": "hold", "h": "use_potion"}[key]}
        elif key not in ("ctrl", "left", "right", "up", "down"):
            return self.pointer(key, player, terrain)
        return None

    def shop(self, key: str, player: Player, terrain: Map) -> Wire | None:
        """Resolve purchase tiles and inventory sale keys."""
        if key == "mouse1":
            for index, item in enumerate(terrain.items):
                x, y, w, h = shop_slot(self.display, index)
                if x <= self.cursor[0] < x + w and y <= self.cursor[1] < y + h:
                    return {"type": "buy", "item": item.identifier}
        if key.isdigit():
            identifier = player.items[int(key) - 1]
            if identifier:
                return {"type": "sell", "item": identifier}
        return None

    def interface(self, player: Player) -> Wire | None:
        """Use the same commands for clickable rank, skill and inventory controls."""
        layout = Layout(self.display)
        if contains(layout.shop, self.cursor):
            self.shopping = True
        for index, key in enumerate(("q", "w", "e", "r", "d", "f")):
            if index < 4 and contains(layout.upgrade(index), self.cursor) and player.skill_points:
                return {"type": "level_up", "ability": key.upper()}
            if contains(layout.skill(index), self.cursor):
                if (index < 4 and player.abilities[index].targeting == "self_cast") or (
                    index == 5 and player.spell == "heal"
                ):
                    return ground_command(self.view(player), key, player.champion.position)
                self.preview = key
        for index, item in enumerate(player.items):
            if contains(layout.item(index), self.cursor):
                if item == "health_potion":
                    return {"type": "use_potion"}
                if item == "sentry_ward":
                    self.preview = "y"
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
