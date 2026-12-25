"""Check supervised combat labels on a real clip with a one-frame persistence estimate."""

import argparse
from collections import Counter
from dataclasses import dataclass, replace
from pathlib import Path
from statistics import mean

from moba_env.arena.camera import Camera
from moba_env.arena.match import Match
from moba_env.arena.observations import Mode, Pixels, labels, sample
from moba_env.arena.recording import playback
from moba_env.arena.spells import SPELLS
from moba_env.arena.view import View


@dataclass(frozen=True)
class Frame:
    replay: Path
    seat: int
    tick: int
    camera: Camera


@dataclass(frozen=True)
class Targets:
    frame: Frame
    attacks: frozenset[tuple[int, str]]
    casts: frozenset[tuple[int, str]]
    health: dict[int, float]
    cooldown: dict[str, float]
    shots: frozenset[tuple[int, int]]
    impacts: frozenset[tuple[int, int]]


def targets(frame: Frame, view: View) -> Targets:
    """Mask unavailable labels at the same projected anchors as the HUD."""
    player = view.player
    if (frame.seat, frame.tick, frame.camera) != (player.seat, player.tick, view.camera):
        raise ValueError("Expected the matching seat, camera and tick")
    masks = labels(view)
    attacks = {
        (u.identity, "windup") for u in player.entities if u.winding_up and view.on_screen(u)
    }
    current = [
        c
        for c in player.recent
        if c.tick == player.tick and view.scene_pixel(view.camera.project(c.origin))
    ]
    attacks.update((c.actor, c.action) for c in current if c.action in ("strike", "release"))
    casts = frozenset((c.actor, c.action) for c in current if c.action in SPELLS)
    shots = Counter(
        (e.owner, e.target)
        for e in player.effects
        if e.kind == "projectile"
        and e.owner is not None
        and e.target is not None
        and view.scene_pixel(view.camera.project(e.position))
    )
    impacts = Counter(
        (c.counterpart, c.actor)
        for c in current
        if c.action == "impact" and c.counterpart is not None
    )
    return Targets(
        frame,
        frozenset(attacks),
        casts,
        {u.identity: u.health for u in masks.units if u.health_visible},
        {a.slot: a.seconds for a in masks.cooldowns if a.visible},
        frozenset(pair for pair, n in shots.items() if n == 1),
        frozenset(pair for pair, n in impacts.items() if n == 1),
    )


def score(
    actual: Targets, prediction: Targets, counts: Counter[str], errors: dict[str, list[float]]
) -> None:
    """Check identity first and compare only health and cooldown keys visible in both frames."""
    if actual.frame != prediction.frame:
        raise ValueError("Expected predictions for this recording, seat, camera and tick")
    counts["frames"] += 1
    counts["attack_phase_labels"] += len(actual.attacks)
    counts["attack_phase_correct"] += len(actual.attacks & prediction.attacks)
    counts["cast_labels"] += len(actual.casts)
    counts["cast_correct"] += len(actual.casts & prediction.casts)
    counts["tracked_impacts"] += len(actual.impacts & prediction.shots)
    errors["health"].extend(
        abs(actual.health[k] - prediction.health[k])
        for k in actual.health.keys() & prediction.health.keys()
    )
    errors["cooldown_seconds"].extend(
        abs(actual.cooldown[k] - prediction.cooldown[k])
        for k in actual.cooldown.keys() & prediction.cooldown.keys()
    )


def persistence(image: Pixels, frame: Frame, previous: Targets) -> Targets:
    """Carry prior labels forward as a scoring fixture, with no learned pixel decoder."""
    if (
        image.width,
        image.height,
    ) != frame.camera.display.size or previous.frame.tick + 1 != frame.tick:
        raise ValueError("Expected consecutive RGB samples")
    return replace(previous, frame=frame)


def paired(match: Match, path: Path, seat: int) -> tuple[Pixels, Targets]:
    """Bind the image and labels once before advancing the mutable replay."""
    pair = sample(match, seat, Mode.PAIRED)
    if pair.pixels is None or pair.vector is None:
        raise ValueError("Expected a complete pair")
    identity = Frame(path, pair.seat, pair.tick, pair.vector.camera)
    return pair.pixels, targets(identity, pair.vector)


def main() -> None:
    """Verify the mid-lane fixture and consume the recording through its final fingerprint."""
    parser = argparse.ArgumentParser()
    parser.add_argument("match", type=Path)
    args = parser.parse_args()
    previous = None
    counts: Counter[str] = Counter()
    errors: dict[str, list[float]] = {"health": [], "cooldown_seconds": []}
    with args.match.open() as stream:
        for match in playback(stream):
            if 1500 <= match.tick <= 1800:
                image, current = paired(match, args.match, 2)
                if previous is not None:
                    score(current, persistence(image, current.frame, previous), counts, errors)
                previous = current
    if (
        counts["frames"] != 300
        or not all(counts[k] for k in ("attack_phase_labels", "cast_labels", "tracked_impacts"))
        or not all(errors.values())
    ):
        raise ValueError(f"Expected a populated 300-tick mid-lane sample, got {counts}")
    print(dict(counts))
    print(
        "Persistence mean absolute errors", {name: mean(values) for name, values in errors.items()}
    )


if __name__ == "__main__":
    main()
