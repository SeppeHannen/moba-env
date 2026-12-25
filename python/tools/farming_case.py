"""Record a hand-checkable Quill drill with a spell kill and a retreat to tower."""

import argparse
from pathlib import Path
from typing import TextIO

from moba_env.arena.baseline import LaneBot
from moba_env.arena.camera import Display, Point
from moba_env.arena.controls import Inputs, aim, tap
from moba_env.arena.match import DRILL_SECONDS, Drill, Match, Settings
from moba_env.arena.recording import Recorder

QUILL = 3


def target_pixel(game: Match) -> Point:
    """Aim at the lowest-health red minion in Quill's view."""
    view = game.view(QUILL)
    target = min(
        (
            u
            for u in view.player.entities
            if u.kind == "minion" and u.team == "red" and view.on_screen(u)
        ),
        key=lambda u: u.health,
    )
    return view.camera.project(target.position)


def kite(game: Match, bot: LaneBot) -> Inputs:
    """Move on the first boundary displaying a release, then click back into the wave."""
    if game.tick < 1237:
        return bot.decide(game.view(QUILL), game.terrain) if bot.due(QUILL, game.tick) else ()
    player = game.view(QUILL).player
    if game.tick in (1250, 1282, 1316):
        return aim(target_pixel(game), "mouse3")
    if any(
        c.action == "release" and c.actor == player.champion.identity and c.tick == game.tick
        for c in player.recent
    ):
        return aim((487, 423), "mouse3")
    return ()


def controls(game: Match, bot: LaneBot) -> Inputs:
    """Override a few decisions at known boundaries, using only screen inputs."""
    if game.tick == 1230:
        return tap("s")
    if game.tick == 1240:
        return tap("r")
    if game.tick == 1339:
        return tap("s") + aim(target_pixel(game), "q")
    if game.tick == 3600:
        return aim(game.settings.display.minimap((4550, 4550), game.terrain.size), "mouse3")
    if game.tick < 3600 and bot.due(QUILL, game.tick):
        return bot.decide(game.view(QUILL), game.terrain)
    return ()


def record(stream: TextIO, kiting: bool) -> None:
    """Write all inputs and the final state for independent playback and scoring."""
    drill = Drill(QUILL, "mid")
    game = Match(
        Settings(display=Display(1280, 720), drill=drill)
        if kiting
        else Settings(seconds=DRILL_SECONDS, drill=drill)
    )
    decide = kite if kiting else controls
    bot = LaneBot("mid")
    recorder = Recorder(stream, game.settings)
    while not game.outcome and (not kiting or game.tick < 1360):
        recorder.record(game.step({QUILL: decide(game, bot)}))
    recorder.finish(game)


def main() -> None:
    """Create a fresh reference recording at the supplied path."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("record", type=Path)
    parser.add_argument("--kite", action="store_true", help="Record a short 720p kiting example")
    args = parser.parse_args()
    path = args.record
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("x") as stream:
        record(stream, args.kite)


if __name__ == "__main__":
    main()
