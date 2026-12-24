"""Record a mid-lane encounter and compare live inspection with policy data on replay."""

from pathlib import Path
from tempfile import mkdtemp

import msgspec
import pygame

from moba_env._core import TICKS_PER_SEC
from moba_env.arena.baseline import LaneBot
from moba_env.arena.match import Match, Settings
from moba_env.arena.observations import Capture, Mode, inspect, labels, sample
from moba_env.arena.recording import live, playback

SEAT = 2
CLIP = range(1500, 1500 + 2 * TICKS_PER_SEC)


def record_encounter(directory: Path) -> None:
    """Save live player captures and the inputs needed to reproduce them."""
    match = Match(Settings(seed=1, seconds=80), {seat: LaneBot() for seat in range(10)})
    with (directory / "match.jsonl").open("x") as stream:
        for state in live(match, None, [], stream):
            if state.tick in CLIP:
                inspect(state, SEAT, directory)


def compare_capture(directory: Path, match: Match) -> None:
    """Check the saved image, visible state and separate labels at one boundary."""
    name = directory / f"seat-{SEAT}-tick-{match.tick}"
    saved = msgspec.json.decode(name.with_suffix(".json").read_bytes(), type=Capture)
    image = pygame.image.load(str(name.with_suffix(".png")))
    observation = sample(match, SEAT, Mode.PAIRED)
    if observation.vector is None or observation.pixels is None:
        raise ValueError(f"Missing paired observation for {name}")
    if (observation.seat, observation.tick) != (SEAT, match.tick):
        raise ValueError(f"Wrong observation identity for {name}")
    if saved != Capture(match.settings, observation.vector, labels(observation.vector)):
        raise ValueError(f"Player data or labels disagree for {name}")
    pixels = observation.pixels
    if (
        image.get_size() != (pixels.width, pixels.height)
        or pygame.image.tobytes(image, "RGB") != pixels.rgb
    ):
        raise ValueError(f"Player pixels disagree for {name}")


def verify_replay(directory: Path) -> None:
    """Consume the entire replay to check the terminal fingerprint as well as the clip."""
    checked = 0
    with (directory / "match.jsonl").open() as stream:
        for match in playback(stream):
            if match.tick in CLIP:
                compare_capture(directory, match)
                checked += 1
    if checked != len(CLIP):
        raise ValueError(f"Expected {len(CLIP)} captures, checked {checked}")


def main() -> None:
    """Keep the recording and paired samples in a fresh directory for visual review."""
    runs = Path("runs")
    runs.mkdir(exist_ok=True)
    directory = Path(mkdtemp(prefix="verification-", dir=runs))
    print(f"Evidence in {directory}", flush=True)
    record_encounter(directory)
    verify_replay(directory)
    print(f"Verified {len(CLIP)} frames for seat {SEAT} and the final match fingerprint")


if __name__ == "__main__":
    main()
