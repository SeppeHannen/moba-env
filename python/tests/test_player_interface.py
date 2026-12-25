"""Gameplay and replay checks using public screen inputs only."""

from dataclasses import replace
from io import StringIO

import pytest

from moba_env.arena.camera import Display, Point
from moba_env.arena.controls import Input, Inputs, aim, hover_target, pick, tap
from moba_env.arena.layout import Box, Layout
from moba_env.arena.match import Match, Settings
from moba_env.arena.recording import Recorder, playback
from moba_env.arena.shop import FILTERS, Shop
from moba_env.arena.view import Equipment


def click(box: Box, button: str = "mouse1") -> Inputs:
    """Aim at the center of the visible control."""
    x, y, w, h = box
    return aim((x + w / 2, y + h / 2), button)


def shop(game: Match, seat: int = 2) -> Shop:
    """Read the layout available to the controlled seat."""
    view = game.view(seat)
    return Shop(game.settings.display, game.terrain, view.player, view.shop)


@pytest.mark.parametrize("display", [Display(320, 180), Display(), Display(1280, 720)])
def test_clickable_stat_intersection_and_recipe(display: Display) -> None:
    """Keep the tree open when buying a component and replay every filter click."""
    game = Match(Settings(display=display))
    stream = StringIO()
    recorder = Recorder(stream, game.settings)

    def send(inputs: Inputs) -> None:
        """Issue real events and keep each tick for a replay comparison."""
        step = game.step({2: inputs})
        assert all(not a.rejected for a in step.actions)
        recorder.record(step)

    send(tap("p"))
    assert set().union(*(i.stats for i in game.terrain.items)) == set(FILTERS)
    for stat in ("ad", "attack_speed"):
        send(click(shop(game).filters[stat]))
    matches = {t.item.identifier: t for t in shop(game).catalog}
    assert matches.keys() == {"stormbow", "blood_banner", "gale_knife", "tempest_edge"}
    send(click(matches["stormbow"].box))
    assert game.view(2).player.gold == 500
    blade = next(t for t in shop(game).tree if t.item.identifier == "iron_blade")
    send(click(blade.box, "mouse3"))
    assert shop(game).focus.identifier == "stormbow"
    assert game.view(2).player.prices["stormbow"] == 2400
    assert game.view(2).player.prices["gale_knife"] == 550
    send(click(shop(game).inventory[0][0]))
    assert "gale_knife" in {t.item.identifier for t in shop(game).upgrades}
    send(click(shop(game).sell))
    assert game.view(2).player.items[0] is None
    send(click(shop(game).filters["max_hp"]))
    assert [t.item.identifier for t in shop(game).catalog] == ["blood_banner"]
    send(click(shop(game).clear))
    assert len(shop(game).catalog) == 36
    send(click(shop(game).recommended))
    assert all(
        t.item.identifier in {"archmage_staff", "focus_orb", "night_bloom", "frost_lens"}
        for t in shop(game).catalog
    )
    recorder.finish(game)
    restored = list(playback(StringIO(stream.getvalue())))[-1]
    assert restored.view(2) == game.view(2)


@pytest.mark.parametrize(
    ("pixel", "delta"),
    [
        ((0, 0), (-90, 90)),
        ((959, 0), (90, 90)),
        ((0, 539), (-90, -90)),
        ((959, 539), (90, -90)),
        ((959, 200), (90, 0)),
    ],
)
def test_edge_pan_until_leave(pixel: Point, delta: Point) -> None:
    """A stationary pointer keeps moving the camera until it leaves or recenters."""
    game = Match(Settings())
    x, y = game.view(2).camera.center
    game.step({2: (Input("cursor", pixel=pixel),)})
    game.step({})
    expected = x + 2 * delta[0], y + 2 * delta[1]
    assert game.view(2).camera.center == expected
    game.step({2: tap("leave")})
    assert game.view(2).camera.center == expected
    game.step({2: tap("space")})
    assert game.view(2).following
    game.step({2: tap("p") + (Input("cursor", pixel=pixel),)})
    assert game.view(2).following


def test_forgiving_hit_does_not_steal_direct_clicks() -> None:
    """Hover, casts and attacks agree on the rim, adjacent bodies and stacked bars."""
    view = Match(Settings()).view(0)
    target = replace(view.player.champion, identity=1, team="red", position=view.camera.center)
    neighbor = replace(target, identity=2, position=view.camera.ground((509, 270)))
    alone = replace(view, player=replace(view.player, entities=(target,)), cursor=(506, 270))
    assert hover_target(alone) == pick(alone) == target
    assert pick(replace(alone, cursor=(514, 270))) is None
    crowd = replace(alone, player=replace(alone.player, entities=(target, neighbor)))
    assert pick(crowd) == neighbor
    for identity, point in crowd.bar_positions().items():
        unit = pick(replace(crowd, cursor=point))
        assert unit and unit.identity == identity


def test_inspection_tracks_enemy_equipment_and_loses_sight() -> None:
    """Use a shielded enemy with a purchased item, then walk out of shared vision."""
    game = Match(Settings())

    def move(point: Point) -> Inputs:
        """Issue a single minimap order."""
        return aim(game.settings.display.minimap(point, game.terrain.size), "mouse3")

    blade = next(t for t in shop(game, 5).catalog if t.item.identifier == "iron_blade")
    game.step(
        {
            0: move((5750, 5750)),
            5: tap("p") + click(blade.box, "mouse3") + tap("p") + move((5900, 5900)),
        }
    )
    assert all(u.seat != 5 for u in game.view(0).player.entities)
    for _ in range(599):
        game.step({})
    view = game.view(0)
    enemy = next(u for u in view.player.entities if u.seat == 5)
    pixel = view.camera.project(enemy.position)
    shield = (Input("down", "ctrl"), *tap("w"), Input("up", "ctrl"), *tap("w"))
    assert all(a.seat == 5 for a in game.step({0: aim(pixel, "mouse1"), 5: shield}).actions)
    selected = game.view(0).inspected
    assert selected and selected.seat == 5 and selected.timers
    assert selected.equipment[0] and selected.equipment[0].identifier == "iron_blade"
    assert not game.view(0).scene_pixel((35, 35))
    game.step({0: click(Layout(game.settings.display).equipment(0)), 5: move((10000, 10000))})
    assert game.view(0).selected == enemy.identity
    for _ in range(200):
        game.step({})
    assert game.view(0).selected is None


def test_cast_holds_movement_until_release() -> None:
    """Movement waits while a paid cast winds up. A second spell cannot overlap it."""
    game = Match(Settings())
    hero = game.view(2).player.champion
    learn = (Input("down", "ctrl"), *tap("q"), Input("up", "ctrl"))
    game.step({2: learn + aim((680, 270), "q")})
    result = game.step({2: aim((550, 200), "d") + aim((650, 270), "mouse3")})
    assert [a.rejected for a in result.actions] == ["disabled", None]
    for _ in range(3):
        current = game.view(2).player.champion
        assert current.position == hero.position and current.motion and current.motion.casting
        game.step({})
    assert game.view(2).player.champion.position == hero.position
    game.step({})
    assert game.view(2).player.champion.position != hero.position
    assert any(c.action == "Arc Bolt" for c in game.view(2).player.recent)


def test_slot_hotkey_and_shop_button_use_the_same_inventory() -> None:
    """Buying via the focused tile makes the stack available outside the shop."""
    game = Match(Settings())
    game.step({2: click(Layout(game.settings.display).shop)})
    assert game.view(2).shopping
    potion = next(t for t in shop(game).quick if t.item.identifier == "health_potion")
    game.step({2: click(potion.box)})
    game.step({2: click(shop(game).buy) * 2})
    stack = game.view(2).player.champion.equipment[0]
    assert stack and stack.count == 2
    game.step({2: click(shop(game).close) + tap("1")})
    stack = game.view(2).player.champion.equipment[0]
    assert not game.view(2).shopping and stack and stack.count == 1


def test_private_purchases_never_appear_in_another_team_view() -> None:
    """Even a different item and stat build in the enemy fountain stays private."""
    pytest.importorskip("moderngl")
    left, right = Match(Settings()), Match(Settings())
    for game, key in [(left, "iron_blade"), (right, "woven_cloak")]:
        tile = next(t for t in shop(game, 5).catalog if t.item.identifier == key)
        game.step({5: tap("p") + click(tile.box, "mouse3") + tap("p")})
    assert left.view(5).player.items != right.view(5).player.items
    assert left.view(0) == right.view(0)
    assert left.pixels(0) == right.pixels(0)


def test_lane_bot_spends_on_distinct_complete_upgrades() -> None:
    """With sufficient income the bot changes build goals after each purchase."""
    from moba_env.arena.baseline import purchase

    game = Match(Settings())
    for seat in range(5):
        view = game.view(seat)
        gear = view.player.champion.equipment
        for index in range(6):
            hero = replace(view.player.champion, equipment=gear)
            player = replace(view.player, champion=hero, gold=20000)
            inputs = purchase(replace(view, player=player), game.terrain)
            display = shop(game, seat)
            cursor = next(event.pixel for event in inputs if event.pixel)
            tile = display.hovered(cursor)
            assert tile and tile.identifier not in player.items
            gear = (*gear[:index], Equipment(tile.identifier, 1), *gear[index + 1 :])
