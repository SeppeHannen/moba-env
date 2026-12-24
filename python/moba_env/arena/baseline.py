"""Small lane heuristic. Its only outputs are physical player inputs."""

from math import dist

from .controls import Input, Inputs, aim, shop_slot, tap
from .view import Entity, Map, View


def purchase(view: View, terrain: Map) -> Inputs:
    """Buy one affordable upgrade through the visible shop."""
    player = view.player
    if (
        None not in player.items
        or dist(player.champion.position, terrain.fountains[player.team]) > 450
    ):
        return ()
    magic = player.role in ("mid", "support")
    for item in terrain.items:
        if (
            item.identifier == ("apprentice_tome" if magic else "iron_blade")
            and item.cost <= player.gold
        ):
            x, y, w, h = shop_slot(view.camera.display, terrain.items.index(item))
            return *tap("p"), *aim((x + w / 2, y + h / 2), "mouse1"), *tap("p")
    return ()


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


def advance(view: View, terrain: Map) -> Inputs:
    """Walk the assigned lane toward the enemy core using minimap clicks."""
    player = view.player
    lane = {"jungle": "mid", "support": "bot"}.get(player.role, player.role)
    path = terrain.lanes[lane]
    enemy = next(
        unit for unit in player.entities if unit.kind == "core" and unit.team != player.team
    )
    route = (*(path if player.team == "blue" else path[::-1]), enemy.position)
    x, y = player.champion.position
    for point in route:
        ahead = point[0] + point[1] - x - y
        if (ahead if player.team == "blue" else -ahead) > 190:
            return aim(view.camera.display.minimap(point, terrain.size), "mouse3")
    return aim(view.camera.display.minimap(enemy.position, terrain.size), "mouse3")


def fight_or_move(view: View, terrain: Map) -> Inputs:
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
    return advance(view, terrain)


class LaneBot:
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
        return *level, *purchase(view, terrain), *fight_or_move(view, terrain)
