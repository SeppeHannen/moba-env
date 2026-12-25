"""Small lane heuristic. Its only outputs are physical player inputs."""

from math import dist

from .controls import Input, Inputs, aim, tap
from .shop import SUGGESTIONS, shop_slot
from .view import Entity, Item, Map, View


def purchase(view: View, terrain: Map) -> Inputs:
    """Buy one affordable upgrade through the visible shop."""
    player = view.player
    if not player.can_trade:
        return ()
    items = {item.identifier: item for item in terrain.items}
    owned = set(player.items)
    goals = SUGGESTIONS[player.role]
    build = (goals[0], "boots", *goals[1:], "ironroot", "spirit_charm")
    goal = next((items[key] for key in build if key not in owned), None)

    def affordable_part(item: Item) -> Item | None:
        """Prefer a complete upgrade, then one missing ingredient, saving for duplicates."""
        if item.identifier in owned:
            return None
        price = player.prices[item.identifier]
        if price <= player.gold and (None in owned or price < item.cost):
            return item
        for key in item.components:
            part = affordable_part(items[key])
            if part:
                return part
        return None

    choice = affordable_part(goal) if goal else None
    if not choice:
        return ()
    x, y, w, h = shop_slot(view.camera.display, terrain.items.index(choice))
    return *tap("p"), *aim((x + w / 2, y + h / 2), "mouse3"), *tap("p")


def priority(view: View, target: Entity) -> float:
    """Prefer a last hit, then nearby threats, then structures."""
    player = view.player
    distance = dist(player.champion.position, target.position)
    if target.kind == "minion" and target.health <= player.attack_damage * 0.9:
        return distance - 1600
    return distance + {"champion": -180, "minion": 0}.get(target.kind, 250)


def attack(view: View, target: Entity) -> Inputs:
    """Aim at the target, optionally casting one ready spell before attacking."""
    player = view.player
    distance = dist(player.champion.position, target.position)
    pixel = view.camera.project(target.position)
    cast: Inputs = ()
    if target.kind == "champion":
        for ability in reversed(player.abilities):
            if (
                not ability.rank
                or ability.cooldown
                or ability.mana > player.mana
                or "ally" in ability.targeting
            ):
                continue
            if distance <= (ability.reach or player.attack_range + 100):
                cast = aim(pixel, ability.slot.lower())
                break
    return *cast, *aim(pixel, "mouse3")


def advance(view: View, terrain: Map, lane: str | None = None) -> Inputs:
    """Walk the assigned lane toward the enemy core using minimap clicks."""
    player = view.player
    lane = lane or {"jungle": "mid", "support": "bot"}.get(player.role, player.role)
    path = terrain.lanes[lane]
    enemy = next(
        unit for unit in player.entities if unit.kind == "core" and unit.team != player.team
    )
    # Lane paths include structure centers. Aim past friendly buildings so
    # reaching the edge of one never leaves the bot chasing an occupied point.
    friendly_buildings = {
        unit.position
        for unit in player.entities
        if unit.team == player.team and unit.kind in ("core", "barracks", "tower", "core_tower")
    }
    route = path if player.team == "blue" else path[::-1]
    x, y = player.champion.position
    for point in route:
        if point in friendly_buildings:
            continue
        ahead = point[0] + point[1] - x - y
        if (ahead if player.team == "blue" else -ahead) > 190:
            return aim(view.camera.display.minimap(point, terrain.size), "mouse3")
    return aim(view.camera.display.minimap(enemy.position, terrain.size), "mouse3")


def fight_or_move(view: View, terrain: Map, lane: str | None = None) -> Inputs:
    """Back off exposed towers and fight visible units through the same cursor."""
    player = view.player
    me = player.champion
    if me.health <= 0 or player.recall is not None:
        return ()
    home = terrain.fountains[player.team]
    minimap = view.camera.display.minimap
    if me.fraction < 0.23:
        return (
            tap("b")
            if dist(me.position, home) > 900
            else aim(minimap(home, terrain.size), "mouse3")
        )
    enemies = [
        u for u in player.entities if u.team not in (player.team, None) and view.on_screen(u)
    ]
    for tower in enemies:
        if (
            tower.kind not in ("tower", "core_tower")
            or dist(tower.position, me.position) > terrain.tower_range + 250
        ):
            continue
        if not any(
            u.kind == "minion"
            and u.team == player.team
            and dist(u.position, tower.position) < terrain.tower_range
            for u in player.entities
        ):
            return aim(minimap(home, terrain.size), "mouse3")
    targets = [u for u in enemies if u.vulnerable and dist(u.position, me.position) < 1050]
    if targets:
        return attack(view, min(targets, key=lambda unit: priority(view, unit)))
    return advance(view, terrain, lane)


class LaneBot:
    def __init__(self, lane: str | None = None) -> None:
        """Choose the player role's normal route or a designated practice lane."""
        self.lane: str | None = lane

    def due(self, seat: int, tick: int) -> bool:
        """Stagger lane decisions without limiting other input sources."""
        return tick % 8 == seat % 8

    def decide(self, view: View, terrain: Map) -> Inputs:
        """Spend available points and gold, then advance or fight."""
        level: Inputs = ()
        if view.player.skill_points:
            learned = sum(a.rank for a in view.player.abilities)
            skill = terrain.level_orders[view.player.champion.name][learned]
            level = Input("down", "ctrl"), *tap(skill.lower()), Input("up", "ctrl")
        return *level, *purchase(view, terrain), *fight_or_move(view, terrain, self.lane)
