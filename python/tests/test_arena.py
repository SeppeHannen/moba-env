"""Public player-path invariants across simulated and displayed matches."""

import io
import os
import subprocess
import sys
from collections.abc import Iterator
from dataclasses import replace
from pathlib import Path
from unittest.mock import Mock

import pytest

from moba_env._core import Engine
from moba_env.arena.baseline import LaneBot
from moba_env.arena.camera import Camera, Display
from moba_env.arena.controls import Input, aim, pick, tap
from moba_env.arena.match import Match, Settings
from moba_env.arena.observations import Mode, labels, sample
from moba_env.arena.recording import Recorder, playback


def test_headless_vector_import() -> None:
    """A fresh vector process never imports SDL."""
    subprocess.run(
        [
            sys.executable,
            "-c",
            """
import sys
from moba_env.arena.observations import Mode,sample
from moba_env.arena.match import Match,Settings
assert sample(Match(Settings()),0,Mode.VECTOR).pixels is None
assert not {'pygame','moderngl','bpy','neural_lab'}.intersection(sys.modules)
""",
        ],
        check=True,
    )


def test_control_boundary_and_silence() -> None:
    """Reject strategic orders and keep a single right-click alive across ticks."""
    engine = Engine(1, player_controls=True)
    for strategy in ("farm", "push"):
        assert engine.issue(0, {"type": strategy, "lane": "mid"}) == "invalid_target"
    target = engine.observe(0)["structures"][0]["id"]
    assert (
        engine.issue(0, {"type": "attack_unit", "target": target, "cast": ["Q"]})
        == "invalid_target"
    )
    with pytest.raises(ValueError):
        Input("down", "push")
    match = Match(Settings())
    view = match.view(0)
    with pytest.raises(ValueError):
        match.step({0: tap("p"), 1: aim((-1.0, 100.0), "mouse3")})
    assert match.view(0) == view
    match.step({0: aim(view.camera.project((800.0, 1300.0)), "mouse3")})
    first = match.view(0).player.champion.position
    match.step({})
    assert match.view(0).player.champion.position[1] > first[1] > view.player.champion.position[1]
    match.step({0: tap("s")})
    stopped = match.view(0).player.champion.position
    match.step({})
    assert match.view(0).player.champion.position == stopped


@pytest.mark.parametrize("zoom", [0.7, 1.0, 1.65])
def test_projection_and_picking(zoom: float) -> None:
    """Screen edges invert and crowds resolve consistently even in mid-air."""
    model = Match(Settings()).view(0)
    camera = Camera(Display(), (5000.0, 5000.0), zoom)
    for point in [(0.0, 0.0), (959.0, 0.0), (1.0, 539.0), (959.0, 539.0)]:
        assert camera.project(camera.ground(point)) == pytest.approx(point)
    for lift in (0.0, 200.0):
        unit = replace(
            model.player.champion,
            identity=1,
            team="red",
            position=camera.ground((5.0, 225.0)),
            lift=lift,
        )
        neighbor = replace(unit, identity=2, position=camera.ground((15.0, 225.0)))
        player = replace(model.player, entities=(neighbor, unit))
        assert pick(replace(model, player=player, camera=camera, cursor=(5.0, 225.0))) == unit
        central = replace(unit, position=camera.center)
        player = replace(player, entities=(central,))
        assert (
            pick(
                replace(
                    model, player=player, camera=camera, cursor=camera.project(camera.center, lift)
                )
            )
            == central
        )


def test_hidden_enemy_and_visual_seed() -> None:
    """Unseen motion changes neither modality. Cosmetic variation changes only pixels."""
    pytest.importorskip("pygame")
    first, second, third = Match(Settings()), Match(Settings()), Match(Settings(visual_seed=9))
    second.step({5: aim((330.0, 330.0), "mouse3")})
    first.step({})
    third.step({})
    assert first.view(5) != second.view(5)
    assert first.fingerprint() != second.fingerprint()
    before = first.fingerprint()
    assert sample(first, 0, Mode.PAIRED) == sample(second, 0, Mode.PAIRED)
    assert sample(first, 0, Mode.VECTOR) == sample(third, 0, Mode.VECTOR)
    assert first.pixels(0) != third.pixels(0)
    assert first.fingerprint() == third.fingerprint() == before
    assert sample(first, 0, Mode.PIXELS).vector is None
    targets = labels(first.view(0))
    assert any(not item.position_visible for item in targets.units)
    assert all(not c.visible for c in targets.cooldowns)


def test_replay_drivers_and_input_equivalence() -> None:
    """Substitute externally supplied controls for bots and compare every tick."""
    settings = Settings(seconds=2)
    original = Match(settings, {seat: LaneBot() for seat in range(1, 10)})
    other = Match(settings)
    stream = io.StringIO()
    recorder = Recorder(stream, settings)
    while not original.outcome:
        step = original.step({0: tap("zoomin") if original.tick == 0 else ()})
        recorder.record(step)
        assert other.step(step.inputs) == step
        assert original.fingerprint() == other.fingerprint()
    recorder.finish(original)
    restored = list(playback(io.StringIO(stream.getvalue())))[-1]
    for seat in range(10):
        assert original.view(seat) == restored.view(seat)
    with pytest.raises(ValueError, match="complete recording"):
        list(playback(io.StringIO(stream.getvalue().splitlines()[0])))


def test_sdl_player_and_capture(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    """Post keyboard and mouse events to SDL and verify the resulting recording."""
    pygame = pytest.importorskip("pygame")
    from moba_env.arena.recording import live
    from moba_env.arena.window import show

    monkeypatch.setenv("SDL_VIDEODRIVER", os.environ.get("ARENA_TEST_DISPLAY", "dummy"))
    pygame.display.init()
    pygame.display.set_mode((960, 540))
    for kind, key in (
        (pygame.KEYDOWN, pygame.K_LCTRL),
        (pygame.KEYDOWN, pygame.K_e),
        (pygame.KEYUP, pygame.K_e),
        (pygame.KEYUP, pygame.K_LCTRL),
    ):
        pygame.event.post(pygame.event.Event(kind, key=key))
    for kind in (pygame.MOUSEBUTTONDOWN, pygame.MOUSEBUTTONUP):
        pygame.event.post(pygame.event.Event(kind, button=3, pos=(550, 190)))
    pygame.event.post(pygame.event.Event(pygame.KEYDOWN, key=pygame.K_F2))
    match = Match(Settings(seconds=1), {seat: LaneBot() for seat in range(1, 10)})
    start = match.view(0)
    stream = io.StringIO()
    inputs: list[Input] = []
    show(live(match, 0, inputs, stream), 0, inputs, tmp_path)
    assert match.view(0).player.abilities[2].rank == 1
    assert match.view(0).player.champion.position != start.player.champion.position
    restored = playback(io.StringIO(stream.getvalue()))
    initial = next(restored)
    capture = pygame.image.load(str(tmp_path / "seat-0-tick-0.png"))
    assert initial.pixels(0) == pygame.image.tobytes(capture, "RGB")
    assert list(restored)[-1].pixels(0) == match.pixels(0)


@pytest.mark.parametrize(
    ("size", "origin", "extent"),
    [
        ((960, 540), (0, 0), (960, 540)),
        ((1280, 800), (0, 40), (1280, 720)),
        ((800, 360), (80, 0), (640, 360)),
    ],
)
def test_window_fits_and_picks_the_same_pixels(
    size: tuple[int, int], origin: tuple[int, int], extent: tuple[int, int]
) -> None:
    """Fit the frame in both orientations and keep its last pixel inside the display."""
    pygame = pytest.importorskip("pygame")
    from moba_env.arena.window import Viewport, translate

    display = Display()
    screen = pygame.Surface(size)
    screen.fill("white")
    viewport = Viewport(display, screen.get_rect())
    viewport.draw(screen, bytes((240, 128, 64)) * display.width * display.height)
    x, y = origin
    width, height = extent
    assert viewport.pixel(origin) == (0, 0)
    assert viewport.pixel((x + width // 2, y + height // 2)) == (480, 270)
    last = (x + width - 1, y + height - 1)
    pixel = viewport.pixel(last)
    assert pixel is not None and display.contains(pixel)
    assert screen.get_at(last).r > 200
    for outside in ((x - 1, y), (x, y - 1), (x + width, y), (x, y + height)):
        if screen.get_rect().collidepoint(outside):
            assert screen.get_at(outside) == pygame.Color("black")
        motion = translate(pygame.event.Event(pygame.MOUSEMOTION, pos=outside), viewport)
        assert motion[0].pixel is not None and display.contains(motion[0].pixel)
        down = pygame.event.Event(pygame.MOUSEBUTTONDOWN, pos=outside, button=3)
        assert translate(down, viewport) == ()
        release = pygame.event.Event(pygame.MOUSEBUTTONUP, pos=outside, button=3)
        assert translate(release, viewport) == (Input("up", "mouse3"),)


def test_resize_during_play_preserves_recorded_aim(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Resize the SDL surface mid-match and compare a click with native-resolution play."""
    pygame = pytest.importorskip("pygame")
    from moba_env.arena.recording import live
    from moba_env.arena.window import show

    monkeypatch.setenv("SDL_VIDEODRIVER", "dummy")
    # Keep the click on the second tick even when a slow runner would skip a frame.
    monkeypatch.setattr("moba_env.arena.window.perf_counter", Mock(return_value=0.0))
    monkeypatch.setattr("moba_env.arena.window.sleep", Mock())
    match = Match(Settings(seconds=1))
    inputs: list[Input] = []
    recording = io.StringIO()

    def resized_frames() -> Iterator[Match]:
        """Click in a larger window and release beyond its right edge."""
        frames = live(match, 0, inputs, recording)
        yield next(frames)
        pygame.display.set_mode((1440, 900), pygame.RESIZABLE)
        pygame.event.post(pygame.event.Event(pygame.MOUSEMOTION, pos=(-1, 200)))
        pygame.event.post(pygame.event.Event(pygame.MOUSEBUTTONDOWN, button=3, pos=(1050, 330)))
        pygame.event.post(pygame.event.Event(pygame.MOUSEBUTTONUP, button=3, pos=(1440, 330)))
        yield from frames

    show(resized_frames(), 0, inputs, tmp_path)
    reference = Match(match.settings)
    reference.step({})
    reference.step({0: aim((700, 190), "mouse3")})
    while not reference.outcome:
        reference.step({})
    assert match.view(0) == reference.view(0)
    restored = list(playback(io.StringIO(recording.getvalue())))[-1]
    assert restored.pixels(0) == reference.pixels(0)


def test_charge_with_player_keys_and_screen_target() -> None:
    """Level Charge, meet in mid using minimap clicks and hit a visible player."""
    match = Match(Settings())
    display = match.settings.display

    def move(x: float) -> tuple[Input, ...]:
        """Right-click the named diagonal destination on the minimap."""
        return aim(display.minimap((x, x), match.terrain.size), "mouse3")

    level = (Input("down", "ctrl"), *tap("e"), Input("up", "ctrl"))
    match.step({0: level + move(5830.0), 5: move(6070.0)})
    for _ in range(610):
        match.step({})
    view = match.view(0)
    target = next(u for u in view.player.entities if u.seat == 5)
    cursor = view.camera.project(target.position)
    assert pick(replace(view, cursor=cursor)) == target
    result = match.step({0: aim(cursor, "e")})
    assert result.actions[0].rejected is None
    heights = []
    for _ in range(22):
        match.step({})
        victim = match.view(5).player.champion
        seen = next(u for u in match.view(0).player.entities if u.seat == 5)
        assert seen.lift == victim.lift
        heights.append(seen.lift)
    assert heights[0] == heights[-1] == 0
    assert max(heights) > 190


def test_camera_shop_and_wheel() -> None:
    """Drive the shop, movement keys and zoom without issuing strategic orders."""
    from moba_env.arena.shop import shop_slot

    match = Match(Settings())
    initial = match.view(2)
    x, y, w, h = shop_slot(initial.camera.display, 0)
    match.step({2: tap("p") + aim((x + w / 2, y + h / 2), "mouse3")})
    assert match.view(2).player.items[0] == match.terrain.items[0].identifier
    match.step({2: tap("1") + tap("p") + tap("zoomin") + (Input("down", "right"),)})
    moved = match.view(2)
    assert moved.player.items[0] is None
    assert moved.camera.center[0] > initial.camera.center[0]
    assert moved.camera.zoom > initial.camera.zoom
    match.step({2: (Input("up", "right"),) + tap("space")})
    assert match.view(2).camera.center == initial.camera.center


def test_every_lane_bot_leaves_base() -> None:
    """A friendly structure at a lane waypoint must not trap either team."""
    from math import dist

    game = Match(Settings(), {seat: LaneBot() for seat in range(10)})
    while game.tick < 250:
        game.step({})
    for seat in range(10):
        player = game.view(seat).player
        assert dist(player.champion.position, game.terrain.fountains[player.team]) > 3000


def test_one_minimap_click_steers_vesper_around_the_base() -> None:
    """Measure the original diagonal walk from the fountain through mid."""
    from math import dist

    game = Match(Settings())
    destination = (6000.0, 6000.0)
    pixel = game.settings.display.minimap(destination, game.terrain.size)
    game.step({2: aim(pixel, "mouse3")})
    while game.tick < 500:
        game.step({})
        position = game.view(2).player.champion.position
        assert dist(position, (1500, 1500)) >= 185
        assert dist(position, (2300, 2300)) >= 155
        assert dist(position, (2900, 2900)) >= 125
    assert game.view(2).player.champion.position == destination
