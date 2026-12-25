"""Play, record or inspect one ten-wave exercise using the normal player interface."""

import argparse
from contextlib import closing
from datetime import datetime
from pathlib import Path

import msgspec

from moba_env._core import Engine

from .baseline import LaneBot
from .camera import Display
from .controls import Input
from .match import DRILL_SECONDS, Drill, Match, Settings
from .recording import live
from .scoring import score


def select(champion: str, team: str, lane: str) -> Drill:
    """Resolve the requested champion from the engine's roster."""
    for row in Engine(1).catalog()["seats"]:
        if row["team"] == team and row["champion"] == champion:
            return Drill(row["seat"], lane)
    raise ValueError(f"Unknown champion {champion} for {team}")


def practice(settings: Settings, path: Path, simulate: bool) -> None:
    """Run one human or headless baseline attempt and seal even a partial drill."""
    drill = settings.drill
    if not drill:
        raise ValueError("Expected a farming setup")
    drivers = {drill.seat: LaneBot(drill.lane)} if simulate else {}
    game = Match(settings, drivers)
    inputs: list[Input] = []
    path.parent.mkdir(parents=True, exist_ok=True)
    with (
        path.open("x") as stream,
        closing(live(game, None if simulate else drill.seat, inputs, stream)) as frames,
    ):
        if simulate:
            for _ in frames:
                pass
        else:
            from .window import show

            show(frames, drill.seat, inputs, path.parent)


def review(path: Path) -> None:
    """Save a detailed sidecar and print the summary after playback verification."""
    with path.open() as stream:
        report = score(stream)
    output = path.with_suffix(".score.json")
    output.write_bytes(msgspec.json.format(msgspec.json.encode(report)))
    print(
        "Wave   Spawned   In reach   Secured   Gold   Unattacked   Unattended   Alive   CS/min   Passive"
    )
    for number, row in [*report.waves.items(), ("Total", report.totals)]:
        print(
            f"{number!s:5} {row.spawned:8} {row.opportunities:10} {row.secured:9} {row.gold:6.0f} {row.no_attack:12} {row.unattended:12} {row.survivors:7} {row.cs_per_minute:8.2f} {row.passive_income:9.1f}"
        )
    print(
        f"{report.end} at tick {report.tick} · {report.engine_cs} engine CS across lanes · {report.rejected} rejected"
    )
    print(report.totals.attacks)
    print(path, output)


def main() -> None:
    """Choose one drill or rescore a saved attempt without starting a window."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--champion", default="vesper", type=str.lower)
    parser.add_argument("--team", choices=["blue", "red"], default="blue")
    parser.add_argument("--lane", choices=["top", "mid", "bot"], default="mid")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--width", type=int, default=960)
    parser.add_argument("--height", type=int, default=540)
    parser.add_argument("--visual-seed", type=int, default=1)
    parser.add_argument("--simulate", action="store_true")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--record", type=Path)
    source.add_argument("--review", type=Path)
    args = parser.parse_args()
    if args.review:
        review(args.review)
        return
    drill = select(args.champion, args.team, args.lane)
    settings = Settings(
        args.seed, DRILL_SECONDS, Display(args.width, args.height), args.visual_seed, drill
    )
    path = args.record or Path("runs/farming") / datetime.now().strftime("%Y%m%d-%H%M%S-%f.jsonl")
    practice(settings, path, args.simulate)
    review(path)


if __name__ == "__main__":
    main()
