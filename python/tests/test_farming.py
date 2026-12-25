"""Integration checks from physical screen input to the verified drill report."""

import subprocess
import sys
from dataclasses import replace
from io import StringIO
from pathlib import Path

import pytest

from moba_env.arena.baseline import LaneBot
from moba_env.arena.camera import Display
from moba_env.arena.controls import aim, hover_target
from moba_env.arena.farming import select
from moba_env.arena.match import Drill, Match, Settings
from moba_env.arena.recording import live, playback
from moba_env.arena.scoring import score


@pytest.mark.parametrize("seat", [2, 7])
@pytest.mark.parametrize("display", [Display(), Display(1280, 720)])
def test_first_wave_independent_picks(seat: int, display: Display) -> None:
    """Aim at every enemy body and every bar on the same frozen decision boundary."""
    game = Match(Settings(display=display, drill=Drill(seat, "mid")))
    bot = LaneBot("mid")
    while game.tick < 1270:
        orders = bot.decide(game.view(seat), game.terrain) if bot.due(seat, game.tick) else ()
        game.step({seat: orders})
    view = game.view(seat)
    targets = [
        u
        for u in view.player.entities
        if u.kind == "minion" and u.team != view.player.team and view.on_screen(u)
    ]
    assert len(targets) == 5
    bars = view.bar_positions()
    clicks = []
    for unit in targets:
        for point in (view.camera.project(unit.position, unit.size), bars[unit.identity]):
            cursor = tuple(map(round, point))
            assert hover_target(replace(view, cursor=cursor)) == unit
            clicks.extend(aim(cursor, "mouse3"))
    results = game.step({seat: tuple(clicks)}).actions
    assert [r.target for r in results] == [u.identity for u in targets for _ in range(2)]
    assert not any(r.rejected for r in results)


def test_partial_drill_and_seat_boundary() -> None:
    """No other seat may interfere, and a partial wave remains unresolved."""
    drill = select("quill", "red", "bot")
    settings = Settings(seed=8, drill=drill)
    with pytest.raises(ValueError):
        Match(settings, {0: LaneBot()})
    game = Match(settings)
    with pytest.raises(ValueError):
        game.step({0: ()})
    stream = StringIO()
    frames = live(game, drill.seat, [], stream)
    for frame in frames:
        if frame.tick == 902:
            break
    frames.close()
    report = score(StringIO(stream.getvalue()))
    assert report.end == "partial" and report.tick == 902
    assert report.totals.survivors == report.totals.spawned == 5
    assert report.totals.opportunities == report.totals.unattended == 0
    assert not hasattr(game.view(drill.seat).player, "drill")
    with pytest.raises(ValueError, match="terminal"):
        score(StringIO(stream.getvalue().replace('"ticks":902', '"ticks":903')))


def test_reference_drill(tmp_path: Path) -> None:
    """Reconcile the independent review with visible awards and engine CS."""
    path = tmp_path / "case.jsonl"
    tool = Path(__file__).parents[1] / "tools" / "farming_case.py"
    subprocess.run([sys.executable, str(tool), str(path)], check=True)
    with path.open() as stream:
        report = score(stream)
    assert report.tick == 8400 and report.end == "time_cap"
    assert list(report.waves) == list(range(1, 11))
    assert sum(w.ticks for w in report.waves.values()) == report.tick
    assert (
        sum(w.secured for w in report.waves.values())
        == report.engine_cs
        == report.totals.secured
        == 10
    )
    assert report.totals.spawned == 53 and report.totals.opportunities == 27
    assert report.totals.no_attack == 9 and report.totals.unattended == 26
    assert report.totals.survivors == 0 and report.totals.cs_per_minute == pytest.approx(10 / 7)
    assert sum(w.passive_income for w in report.waves.values()) == pytest.approx(1080)
    assert report.totals.passive_income == pytest.approx(1080)
    assert [c.tick for c in report.commands if c.result.rejected] == [1240]
    victims = list(report.minions.values())
    assert sum(u.killer == "tower" for u in victims) == 10
    assert any(u.death == 1595 and sum(h.tick == 1595 for h in u.hits) > 1 for u in victims)
    spell = next(u for u in victims if u.death == 1345)
    hit = spell.hits[-1]
    assert (
        hit.command and hit.command.tick == 1339 and hit.command.result.ability == hit.slot == "Q"
    )
    assert hit.release == hit.tick == 1345 and hit.lost == 12 and spell.gold == 26
    attacks = {a.start: a for u in victims for a in u.attacks}
    kill = attacks[1445]
    assert kill.command and kill.command.minion == kill.unit and kill.command.tick == 1347
    assert (kill.release, kill.impact, kill.outcome) == (1453, 1459, "lethal_contact")
    assert attacks[1475].outcome == "died_before_release"
    assert attacks[1585].release == 1593 and attacks[1585].outcome == "died_in_flight"
    assert attacks[1828].outcome == attacks[3000].outcome == "canceled"
    assert report.totals.attacks["nonlethal"] == 39

    awards = []
    expected = {
        1345: "Volley",
        1478: "lost_target",
        1595: "lost_shot",
        1836: "cancel",
        3004: "cancel",
    }
    with path.open() as stream:
        for game in playback(stream):
            if (
                game.tick not in expected
                and game.tick != 1279
                and not any(u.death == game.tick and u.gold for u in victims)
            ):
                continue
            player = game.view(3).player
            cues = [c for c in player.recent if c.tick == game.tick]
            awards.extend(c.amount for c in cues if c.action == "last_hit")
            if game.tick in expected:
                assert expected[game.tick] in {c.action for c in cues}
            if game.tick in (1279, 1345):
                amounts = {c.action: c.amount for c in cues if c.actor == spell.observed}
                if game.tick == 1279:
                    assert amounts["damage"] == 84 and amounts["dealt"] == 72
                else:
                    assert amounts["dealt"] == 12
                assert not any(c.action == "dealt" for c in game.view(2).player.recent)
    assert sum(awards) == report.totals.gold == 289
