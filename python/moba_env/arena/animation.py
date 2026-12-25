"""Sample poses from visible ticks. Drawing a frame never advances an animation."""

from dataclasses import dataclass
from math import atan2

from .spells import SPELLS
from .view import Entity, View


@dataclass(frozen=True)
class Pose:
    clip: str
    phase: float
    yaw: float


def pose(view: View, unit: Entity, fraction: float = 0.0) -> Pose:
    """Choose one visible action with contact aligned to the real release tick."""
    player = view.player
    motion = unit.motion
    yaw = 2.3 if unit.team == "blue" else -0.8
    if motion and motion.heading != (0.0, 0.0):
        x, y = motion.heading
        yaw = atan2(x, -y)
    if unit.kind not in ("minion", "champion", "monster"):
        return Pose("rest", 0, yaw)
    phase = ((player.tick + fraction + unit.identity % 20) % 20) / 20
    if unit.health <= 0:
        death = next(c for c in player.recent if c.action == "death" and c.actor == unit.identity)
        return Pose("death", min(1.0, (player.tick + fraction - death.tick) / 10), yaw)
    if unit.lift or "stun" in unit.statuses:
        return Pose("stun", phase, yaw)
    if unit.dashing:
        return Pose("dash", 0.5, yaw)
    if motion and motion.recalling:
        return Pose("recall", phase, yaw)
    if motion and motion.casting:
        return Pose("cast", motion.casting.progress * 0.5, yaw)
    if motion and motion.windup:
        contact = 0.55 if unit.kind == "minion" else 0.48
        return Pose("attack", motion.windup * contact, yaw)
    hurt = None
    for cue in reversed(player.recent):
        if cue.actor != unit.identity:
            continue
        age = player.tick + fraction - cue.tick
        if cue.action == "spawn" and age < 10:
            return Pose("spawn", age / 10, yaw)
        if cue.action == "damage" and age < 5:
            hurt = Pose("hurt", (age + 1) / 6, yaw)
        if cue.action in ("strike", "release") and age < 6:
            if motion and motion.moving and age >= 2:
                break
            if cue.destination and cue.destination != cue.origin:
                yaw = atan2(cue.destination[0] - cue.origin[0], cue.origin[1] - cue.destination[1])
            return Pose("attack", 0.55 + age * 0.075, yaw)
        if cue.action in SPELLS and age < 9:
            if cue.destination and cue.destination != cue.origin:
                yaw = atan2(cue.destination[0] - cue.origin[0], cue.origin[1] - cue.destination[1])
            return Pose("cast", 0.5 + age / 18, yaw)
    if hurt:
        return hurt
    return Pose("walk" if motion and motion.moving else "idle", phase, yaw)


def remnants(view: View) -> list[Entity]:
    """Show public ruins and brief falls only for deaths actually observed."""
    bodies = [
        Entity(u.identity, "ruins", "ruins", u.team, u.position, 0, u.maximum)
        for u in view.player.ruins
    ]
    for event in view.player.recent:
        if (
            event.action != "death"
            or event.body in ("building", "ward")
            or view.player.tick - event.tick >= 12
        ):
            continue
        bodies.append(
            Entity(event.actor, event.kind, event.body, event.team, event.origin, 0.0, 1.0)
        )
    return [u for u in bodies if view.camera.display.contains(view.camera.project(u.position))]
