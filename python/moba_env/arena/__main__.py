"""Launch a player match or inspect a physical recording."""

import argparse
from contextlib import closing, nullcontext
from pathlib import Path

from .baseline import LaneBot
from .camera import Display
from .controls import Input
from .match import Match, Settings
from .observations import inspect
from .recording import live, playback


def main() -> None:
    """Run the selected local client, replay or offscreen capture."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seat", type=int, choices=range(10), default=2)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument(
        "--lane",
        action="store_true",
        help="Practice against the matching opponent with other champions idle",
    )
    parser.add_argument("--visual-seed", type=int, default=1)
    parser.add_argument("--width", type=int, default=960)
    parser.add_argument("--height", type=int, default=540)
    parser.add_argument("--seconds", type=int, default=2400)
    parser.add_argument("--output", type=Path, default=Path("runs/inspection"))
    parser.add_argument("--capture", type=int, metavar="TICK")
    driver = parser.add_mutually_exclusive_group()
    driver.add_argument("--watch", action="store_true", help="Watch all bots live")
    driver.add_argument("--simulate", action="store_true", help="Run all bots without graphics")
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--record", type=Path)
    source.add_argument("--replay", type=Path)
    args = parser.parse_args()
    if args.replay and (args.watch or args.simulate or args.lane):
        parser.error("Choose either a new bot match or playback")

    if args.replay:
        with args.replay.open() as stream:
            frames = playback(stream)
            if args.capture is None:
                from .window import show

                show(frames, args.seat, None, args.output)
            else:
                found = False
                for state in frames:
                    if state.tick == args.capture:
                        inspect(state, args.seat, args.output)
                        found = True
                if not found:
                    parser.error("Expected a tick inside the recording")
        return
    if args.capture is not None:
        parser.error("--capture requires --replay")
    settings = Settings(args.seed, args.seconds, Display(args.width, args.height), args.visual_seed)
    all_bots = args.simulate or args.watch
    seats = (
        (args.seat, args.seat + 5 if args.seat < 5 else args.seat - 5) if args.lane else range(10)
    )
    match = Match(settings, {seat: LaneBot() for seat in seats if all_bots or seat != args.seat})
    inputs: list[Input] = []
    if args.record:
        args.record.parent.mkdir(parents=True, exist_ok=True)
    with (
        args.record.open("x") if args.record else nullcontext() as stream,
        closing(live(match, None if all_bots else args.seat, inputs, stream)) as game,
    ):
        if args.simulate:
            for _ in game:
                pass
        else:
            from .window import show

            show(game, args.seat, None if all_bots else inputs, args.output)
    if match.outcome:
        print(match.outcome)


if __name__ == "__main__":
    main()
