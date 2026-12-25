"""Integration checks from physical screen input to the verified drill report."""

import subprocess
import sys
from dataclasses import replace
from io import StringIO
from math import dist
from pathlib import Path

import pytest

from moba_env.arena.baseline import LaneBot
from moba_env.arena.camera import Display
from moba_env.arena.controls import aim, hover_target, tap
from moba_env.arena.farming import select
from moba_env.arena.hud import combat_labels
from moba_env.arena.match import Drill, Match, Settings
from moba_env.arena.recording import Recorder, live, playback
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
        == 11
    )
    assert report.totals.spawned == 53 and report.totals.opportunities == 33
    assert report.totals.no_attack == 13 and report.totals.unattended == 20
    assert report.totals.survivors == 0 and report.totals.cs_per_minute == pytest.approx(11 / 7)
    assert sum(w.passive_income for w in report.waves.values()) == pytest.approx(1080)
    assert report.totals.passive_income == pytest.approx(1080)
    assert [c.tick for c in report.commands if c.result.rejected] == [1240]
    victims = list(report.minions.values())
    assert sum(u.killer == "tower" for u in victims) == 16
    assert any(u.death == 3315 and sum(h.tick == 3315 for h in u.hits) > 1 for u in victims)
    spells = [u for u in victims if u.death == 1345]
    assert sorted(u.hits[-1].lost for u in spells) == [192, 252]
    for victim in spells:
        hit = victim.hits[-1]
        assert hit.command and hit.command.tick == 1339
        assert hit.command.result.ability == hit.slot == "Q"
        assert hit.release == hit.tick == 1345 and victim.gold == 26
    shared = next(u for u in victims if any(a.impact == 3344 for a in u.attacks))
    assert sorted(h.lost for h in shared.hits if h.tick == 3344) == pytest.approx([24.48, 75])
    attacks = {a.start: a for u in victims for a in u.attacks}
    kill = attacks[1467]
    assert kill.command and kill.command.minion == kill.unit and kill.command.tick == 1363
    assert (kill.release, kill.impact, kill.outcome) == (1475, 1481, "lethal_contact")
    assert attacks[2724].outcome == "died_before_release"
    assert attacks[3475].release == 3482 and attacks[3475].outcome == "died_in_flight"
    assert attacks[1279].outcome == "canceled"
    assert report.totals.attacks["nonlethal"] == 41

    awards = []
    expected = {
        1345: "Volley",
        2726: "lost_target",
        3488: "lost_shot",
        1284: "cancel",
    }
    with path.open() as stream:
        for game in playback(stream):
            if (
                game.tick not in expected
                and game.tick != 3344
                and not any(u.death == game.tick and u.gold for u in victims)
            ):
                continue
            player = game.view(3).player
            cues = [c for c in player.recent if c.tick == game.tick]
            awards.extend(c.amount for c in cues if c.action == "last_hit")
            if game.tick in expected:
                assert expected[game.tick] in {c.action for c in cues}
            if game.tick in (3344, 1345):
                dealt = {c.actor: c.amount for c in cues if c.action == "dealt"}
                if game.tick == 3344:
                    damage = next(
                        c.amount
                        for c in cues
                        if c.action == "damage" and c.actor == shared.observed
                    )
                    assert damage == pytest.approx(99.48) and dealt[shared.observed] == 75
                else:
                    for victim in spells:
                        assert dealt[victim.observed] == victim.hits[-1].lost
                current = [label.text for label in combat_labels(game.view(3)) if label.age == 0]
                assert sorted(text for text in current if text.isdecimal()) == sorted(
                    str(round(amount)) for amount in dealt.values()
                )
                assert not any(c.action == "dealt" for c in game.view(2).player.recent)
                assert not list(combat_labels(game.view(2)))
    assert sum(awards) == report.totals.gold == 236


def test_player_wave_cadence_and_flight() -> None:
    """Track one visible caster salvo and the first melee trades through real controls."""
    game = Match(Settings(drill=Drill(2, "mid")))
    # Observe from behind the wave so Vesper does not draw minion aggro.
    game.step({2: aim(game.settings.display.minimap((5500, 5500), game.terrain.size), "mouse3")})
    while game.tick < 1248:
        game.step({})
    shots = {
        (e.owner, e.target): e.position
        for e in game.view(2).player.effects
        if e.team == "blue" and e.kind == "projectile"
    }
    assert len(shots) == 2
    game.step({})
    flying = {(e.owner, e.target): e for e in game.view(2).player.effects}
    for identity, origin in shots.items():
        shot = flying[identity]
        assert dist(shot.position, origin) == pytest.approx(62.5, abs=0.001)
        assert shot.spell is None
    assert any(c.action == "damage" for c in game.view(2).player.recent)
    assert not list(combat_labels(game.view(2)))
    impacts = {}
    strikes = {}
    releases = {}
    while game.tick <= 1288:
        for cue in game.view(2).player.recent:
            if cue.tick != game.tick:
                continue
            if cue.action == "impact" and (cue.counterpart, cue.actor) in shots:
                impacts[cue.counterpart, cue.actor] = cue.tick
            if cue.body == "melee" and cue.action == "strike":
                strikes.setdefault(cue.actor, []).append(cue.tick)
            if cue.body == "caster" and cue.action == "release" and cue.team == "blue":
                releases[cue.actor, cue.counterpart] = cue.tick
        game.step({})
    assert impacts == dict.fromkeys(shots, 1255)
    assert releases == dict.fromkeys(shots, 1288)
    assert len(strikes) == 6 and all(ticks == [1249, 1271] for ticks in strikes.values())


@pytest.mark.parametrize("cast_tick, award", [(2716, 26), (2717, 0)])
def test_volley_at_grace_deadline(cast_tick: int, award: int) -> None:
    """Replay two casts one tick apart against the same three-minion volley."""
    seat = 3
    game = Match(Settings(drill=Drill(seat, "mid")))
    bot = LaneBot("mid")
    stream = StringIO()
    recorder = Recorder(stream, game.settings)
    while game.tick < 2711:
        orders = bot.decide(game.view(seat), game.terrain) if bot.due(seat, game.tick) else ()
        recorder.record(game.step({seat: orders}))
    recorder.record(game.step({seat: tap("s")}))
    while game.tick < cast_tick:
        game.step({})
    point = (542, 187)
    victim = hover_target(replace(game.view(seat), cursor=point))
    assert victim and victim.kind == "minion" and victim.health < 1
    recorder.record(game.step({seat: aim(point, "q")}))
    while game.tick < 2721:
        game.step({})
    held = next(u for u in game.view(seat).bar_units if u.identity == victim.identity)
    assert held.health == 1
    while game.tick < 2724:
        game.step({})
    recorder.finish(game)
    report = score(StringIO(stream.getvalue()))
    result = next(u for u in report.minions.values() if u.observed == victim.identity)
    assert sum(h.tick == 2721 for h in result.hits) == 3
    assert result.death == 2722 and result.gold == award
    assert result.killer == ("player" if award else "minion")
