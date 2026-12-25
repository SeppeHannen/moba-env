"""Public input, visible facts, and presentation regressions."""

from math import dist

import pytest

from moba_env.arena.camera import Camera, Display
from moba_env.arena.controls import Input, aim, tap
from moba_env.arena.layout import Layout
from moba_env.arena.match import Match, Settings
from moba_env.arena.observations import Mode, labels, prepare, sample


@pytest.mark.parametrize("zoom", [0.7, 1.0, 1.65])
@pytest.mark.parametrize("display", [Display(), Display(1280, 720), Display(640, 480)])
def test_clip_matrix_matches_input_rays(display: Display, zoom: float) -> None:
    """Check all four edges and several heights with the actual shader transform."""
    camera = Camera(display, (6830.0, 4920.0), zoom)
    matrix = camera.projection()
    for x in (0, display.width // 2, display.width - 1):
        for y in (0, display.height // 2, display.height - 1):
            point = camera.ground((x, y))
            assert camera.project(point) == pytest.approx((x, y))
            for z in [0.0, 100.0, 200.0]:
                vertex = (*point, z, 1)
                u, v, _, w = [
                    sum(a * b for a, b in zip(matrix[i : i + 4], vertex, strict=True))
                    for i in range(0, 16, 4)
                ]
                assert (
                    (1 + u / w) * display.width / 2,
                    (1 + v / w) * display.height / 2,
                ) == pytest.approx(camera.project(point, z))


def test_preview_cancel_and_cast() -> None:
    """A rank click, canceled preview, focus loss and genuine release are different actions."""
    game = Match(Settings())
    layout = Layout(game.settings.display)
    x, y, w, h = layout.upgrade(0)
    game.step({2: aim((x + w / 2, y + h / 2), "mouse1")})
    assert game.view(2).player.abilities[0].rank == 1
    press = (Input("down", "shift"), Input("cursor", pixel=(630, 210)), Input("down", "q"))
    for cancel in (tap("mouse3"), tap("cancel")):
        game.step({2: press})
        assert game.view(2).preview == "q"
        assert not game.step({2: cancel + (Input("up", "q"), Input("up", "shift"))}).actions
        assert game.view(2).preview is None and not game.view(2).held
        assert not game.view(2).player.recent
    game.step({2: press})
    assert game.step({2: (Input("up", "q"), Input("up", "shift"))}).actions[0].rejected is None
    assert not any(c.action == "Arc Bolt" for c in game.view(2).player.recent)
    for _ in range(game.view(2).player.abilities[0].cast_ticks):
        game.step({})
    assert any(c.action == "Arc Bolt" for c in game.view(2).player.recent)
    (bolt,) = game.view(2).player.effects
    assert bolt.spell == "Arc Bolt" and bolt.owner == game.view(2).player.champion.identity
    assert not game.view(7).player.effects
    assert game.step({2: tap("q")}).actions[0].rejected == game.view(2).feedback
    game.step({2: (Input("down", "tab"),)})
    assert not any(c.visible for c in labels(game.view(2)).cooldowns)
    for _ in range(20):
        game.step({})
    assert not game.view(2).feedback


def test_invalid_and_support_targets() -> None:
    """Resolve the actual allied target, and expose the cast only to observers."""
    game = Match(Settings())
    game.step({4: (Input("down", "ctrl"), *tap("e"), Input("up", "ctrl"))})
    game.step({4: aim((260.0, 190.0), "e")})
    assert game.view(4).feedback == "invalid_target"
    view = game.view(4)
    ally = next(u for u in view.player.entities if u.seat == 0)
    game.step({4: aim(view.camera.project(ally.position), "e")})
    for seat in (0, 4):
        cue = next(c for c in game.view(seat).player.recent if c.action == "Bulwark")
        assert cue.counterpart == ally.identity
    assert not game.view(5).player.recent
    motion = game.view(0).player.champion.motion
    assert motion and motion.shield > 0


def test_isolated_pixel_work_and_fog() -> None:
    """A hidden cast, ward, seat switch and skipped frames cannot change this player's pixels."""
    pytest.importorskip("moderngl")
    left, right = Match(Settings()), Match(Settings())
    right.step(
        {
            7: (Input("down", "ctrl"), *tap("q"), Input("up", "ctrl"))
            + aim((380, 310), "q")
            + aim((520, 240), "t")
        }
    )
    left.step({})
    motion = right.view(7).player.champion.motion
    assert motion and motion.casting and motion.casting.name == "Arc Bolt"
    frozen = prepare(right, 2, Mode.PAIRED)
    reference = sample(left, 2, Mode.PAIRED)
    assert right.pixels(7) != left.pixels(7)
    for _ in range(8):
        right.step({})
        left.step({})
        right.pixels(7)
    assert frozen() == reference
    assert sample(right, 2, Mode.PAIRED) == sample(left, 2, Mode.PAIRED)
    assert right.fingerprint() != left.fingerprint()


def test_volley_uses_catalog_geometry() -> None:
    """The endpoint controls direction while the full width and reach come from the game."""
    pytest.importorskip("pygame")
    from moba_env.arena.effects import preview_shape

    game = Match(Settings())
    shape = game.terrain.shapes["Volley"]
    a, b, c, _ = preview_shape(shape, (100.0, 120.0), (101.0, 120.0))
    assert dist(a, b) == pytest.approx(shape.reach)
    assert dist(b, c) == pytest.approx(shape.width)


def test_disabling_motion_art_does_not_change_game() -> None:
    """A visual mesh replacement changes pixels and leaves subsequent actions identical."""
    pytest.importorskip("moderngl")
    from moba_env.arena.render import Renderer

    match = Match(Settings())
    scene = match.scene(0)
    renderer = Renderer(match.terrain, match.settings.display, 1)
    original = renderer.draw(*scene)
    renderer.world.geometry["gravel"] = renderer.world.geometry["thorn"]
    assert original != renderer.draw(*scene)
    reference = Match(Settings())
    for game in (match, reference):
        game.step({0: aim((602, 210), "mouse3")})
    assert reference.fingerprint() == match.fingerprint()
    assert reference.view(0) == match.view(0)


def test_visual_seed_validation() -> None:
    """Reject invalid appearance settings before any draw."""
    with pytest.raises(ValueError, match="visual seed"):
        Settings(visual_seed=-1)


def test_unseen_wall_crossing_and_brush() -> None:
    """Check that the caster enters sight without revealing the hidden origin."""
    game = Match(Settings())

    def move(point: tuple[float, float]) -> tuple[Input, ...]:
        """Walk through the minimap to a known side of the pit."""
        return aim(game.settings.display.minimap(point, game.terrain.size), "mouse3")

    game.step(
        {
            2: (Input("down", "ctrl"), *tap("e"), Input("up", "ctrl")) + move((4200, 6880)),
            7: move((4200, 7500)),
        }
    )
    while game.tick < 800:
        game.step({})
    assert not any(u.seat == 2 for u in game.view(7).player.entities)
    game.step({2: aim(game.view(2).camera.project((4200, 7270)), "e")})
    seen = next(u for u in game.view(7).player.entities if u.seat == 2)
    assert seen.position == pytest.approx((4200.0, 7270.0))
    assert seen.motion and not seen.motion.moving and seen.motion.heading == (0.0, 0.0)
    assert all(c.action != "Blink" for c in game.view(7).player.recent)
    assert any(c.action == "Blink" for c in game.view(2).player.recent)
    game.step({2: move((5000, 6200)), 7: move((5340, 6200))})
    while game.tick < 1030:
        game.step({})
    assert not any(u.seat == 2 for u in game.view(7).player.entities)
    game.step({7: move((5050, 6160))})
    while game.tick < 1100:
        game.step({})
    assert any(u.seat == 2 for u in game.view(7).player.entities)


def test_ground_texture_upload_order() -> None:
    """An asymmetric pigment must reach the shader in RGB order without a second copy."""
    from moba_env.arena.landscape import Basin

    atlas = Basin(Match(Settings()).terrain, 1).surface
    assert atlas.get_size() == (4096, 4096)
    atlas.set_at((0, 0), (12, 72, 152))
    assert bytes(memoryview(atlas.get_view("1")).cast("B")[:3]) == bytes((12, 72, 152))


def test_caster_shots_reach_the_final_frame() -> None:
    """Remove each shot separately and check for local contrast after HUD composition."""
    from dataclasses import replace

    import numpy as np

    from moba_env.arena.baseline import LaneBot
    from moba_env.arena.match import Drill
    from moba_env.arena.render import Renderer

    display = Display(1280, 720)
    game = Match(Settings(display=display, drill=Drill(2, "mid")), {2: LaneBot("mid")})
    while game.tick < 1250:
        game.step({})
    view, fog = game.scene(2)
    renderer = Renderer(game.terrain, display, game.settings.visual_seed)
    shape = (display.height, display.width, 3)
    complete = np.frombuffer(renderer.draw(view, fog), np.uint8).reshape(shape).astype(np.int16)
    effects = view.player.effects
    assert len(effects) == 4
    for shot in effects:
        assert shot.kind == "projectile"
        remaining = tuple(e for e in effects if e is not shot)
        partial = replace(view, player=replace(view.player, effects=remaining))
        without = np.frombuffer(renderer.draw(partial, fog), np.uint8).reshape(shape)
        x, y = map(round, view.camera.project(shot.position, 72))
        patch = np.s_[y - 6 : y + 7, x - 6 : x + 7]
        change = np.abs(complete[patch] - without[patch]).max(axis=2)
        assert np.count_nonzero(change > 48) >= 5
