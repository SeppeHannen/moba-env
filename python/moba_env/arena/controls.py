"""Screen controls. World coordinates and observed ids stay behind this boundary."""

from dataclasses import dataclass, field
from typing import Literal

from msgspec import Struct

from .camera import Camera, Display, Point
from .view import Entity, Map, Player, View, Wire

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
    camera = view.camera
    hits = []
    for unit in view.player.entities:
        if (unit.team == view.player.team) != friendly or not view.on_screen(unit):
            continue
        distance = camera.pick_distance(unit.position, unit.lift + unit.size * 1.65, view.cursor)
        if distance <= max(4.0, unit.size * camera.scale(unit.position[1])):
            hits.append((distance, unit.identity, unit))
    return min(hits)[2] if hits else None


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
    feedback: str = ""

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
            self.feedback,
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
            return None
        if key in self.held:
            return None
        self.held.add(key)
        self.feedback = ""
        if key == "space":
            self.center = None
        elif key in ("zoomin", "zoomout"):
            self.zoom = min(1.65, max(0.7, self.zoom * (1.12 if key == "zoomin" else 1 / 1.12)))
        elif key == "p":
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

    def pointer(self, key: str, player: Player, terrain: Map) -> Wire | None:
        """Give the minimap priority over scene picking."""
        view = self.view(player)
        destination = self.display.map_click(self.cursor, terrain.size)
        if destination is not None:
            if key == "mouse1":
                self.center = destination
            if key == "mouse3":
                return {"type": "move_to", "point": destination}
        if key in ("mouse3", "a") and not destination and not view.scene_pixel(self.cursor):
            return None
        point = destination or view.camera.ground(self.cursor)
        ground = (min(terrain.size, max(0.0, point[0])), min(terrain.size, max(0.0, point[1])))
        return ground_command(view, key, ground)
