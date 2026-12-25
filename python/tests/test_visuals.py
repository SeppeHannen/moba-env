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
    visible = next(u for u in game.view(7).player.entities if u.seat == 2)
    assert visible.motion and visible.motion.in_brush
    game.step({2: move((5400, 6200))})
    while game.tick < 1150:
        game.step({})
    outside = game.view(2).player.champion
    assert outside.motion and not outside.motion.in_brush


def test_brush_shades_only_the_model() -> None:
    """Compare the same champion in the same scene with only brush shading disabled."""
    from dataclasses import replace

    import numpy as np

    from moba_env.arena.render import Renderer

    game = Match(Settings())
    display = game.settings.display
    game.step({2: aim(display.minimap((5000, 6200), game.terrain.size), "mouse3")})
    while game.tick < 680:
        game.step({})
    view, fog = game.scene(2)
    hero = view.player.champion
    assert hero.motion and hero.motion.in_brush
    clear = replace(hero, motion=replace(hero.motion, in_brush=False))
    entities = tuple(clear if u.identity == hero.identity else u for u in view.player.entities)
    control = replace(view, player=replace(view.player, champion=clear, entities=entities))
    renderer = Renderer(game.terrain, display, game.settings.visual_seed)
    shaded = renderer.draw(view, fog)
    opaque = renderer.draw(control, fog)
    assert renderer.draw(view, fog) == shaded
    different = (
        (np.frombuffer(shaded, np.uint8) != np.frombuffer(opaque, np.uint8))
        .reshape(display.height, display.width, 3)
        .any(axis=2)
    )
    x, y = map(round, view.camera.project(hero.position))
    assert different.sum() > 200
    assert different[y - 48 : y + 20, x - 40 : x + 40].sum() == different.sum()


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

    from moba_env.arena.match import Drill
    from moba_env.arena.render import Renderer

    display = Display(1280, 720)
    game = Match(Settings(display=display, drill=Drill(2, "mid")))
    game.step({2: aim(display.minimap((5500, 5500), game.terrain.size), "mouse3")})
    while game.tick < 1246:
        game.step({})
    view, fog = game.scene(2)
    renderer = Renderer(game.terrain, display, game.settings.visual_seed)
    # The body faces the target without drawing a connector to its aiming point.
    winding = [u for u in view.bar_units if u.kind == "minion" and u.winding_up]
    assert len(winding) == 10 and all(u.motion and u.motion.aim for u in winding)
    bodies = tuple(
        replace(u, motion=replace(u.motion, aim=None)) if u.motion else u
        for u in view.player.entities
    )
    no_aim = replace(view, player=replace(view.player, entities=bodies))
    assert renderer.draw(view, fog) == renderer.draw(no_aim, fog)
    while game.tick < 1250:
        game.step({})
    view, fog = game.scene(2)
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


def test_spell_amounts_follow_equipment_and_frozen_frames() -> None:
    """Buying and selling AP changes future frames while a queued pair keeps its formula."""
    from moba_env.arena.shop import shop_slot
    from moba_env.arena.tooltips import spell_formula

    match = Match(Settings())
    layout = Layout(match.settings.display)
    q = match.view(2).player.abilities[0]
    assert q.rank == 0 and q.amount and q.amount.total == 190
    x, y, w, h = layout.upgrade(0)
    match.step({2: aim((x + w / 2, y + h / 2), "mouse1")})
    index = next(
        i for i, item in enumerate(match.terrain.items) if item.identifier == "apprentice_tome"
    )
    x, y, w, h = shop_slot(match.settings.display, index)
    buy = tap("p") + aim((x + w / 2, y + h / 2), "mouse3") + tap("p")
    x, y, w, h = layout.skill(0)
    match.step({2: buy + (Input("cursor", pixel=(x + w / 2, y + h / 2)),)})
    queued = prepare(match, 2, Mode.PAIRED)
    image = match.pixels(2)
    match.step({2: tap("p") + tap("1") + tap("p")})
    assert match.view(2).player.abilities[0].amount == q.amount

    pair = queued()
    assert pair.pixels and pair.pixels.rgb == image and pair.vector
    bolt, well, blink, starfall = pair.vector.player.abilities
    assert bolt.rank == 1 and bolt.amount and bolt.amount.stat_value == 25
    assert bolt.amount.total == 194.5 and bolt.amount.kind == "magic"
    assert [r.amount.total for r in bolt.progression if r.amount] == [
        194.5,
        279.5,
        359.5,
        384.5,
        409.5,
    ]
    assert spell_formula(bolt.amount) == ("Magic damage    190 + 0.18 × 25 AP = 194.5",)
    assert well.amount and well.amount.total == 168.75
    assert blink.amount is None
    assert starfall.amount and starfall.amount.pulses == 4
    assert starfall.amount.per_pulse == 90.4375


def test_caster_terms_and_conditional_damage() -> None:
    """Keep attack bonuses, target scaling, healing and utility distinct for both teams."""
    from moba_env.arena.tooltips import spell_formula

    match = Match(Settings())
    for side in (0, 5):
        gravel, thorn, _, quill, mender = [match.view(side + i).player for i in range(5)]
        bonus = gravel.abilities[0].amount
        assert bonus and bonus.kind == "bonus_physical" and bonus.stat_value == gravel.attack_damage
        shield = gravel.abilities[1].amount
        assert shield and shield.kind == "shield" and shield.stat_value == gravel.champion.maximum
        hunt = thorn.abilities[3].amount
        assert hunt and hunt.missing_health_ratio == 0.2
        assert hunt.total == pytest.approx(hunt.base + hunt.ratio * thorn.attack_damage)
        assert "missing HP on contact" in spell_formula(hunt)[1]
        assert thorn.spell_amount.kind == "true_damage" and thorn.spell_amount.total == 450
        assert quill.abilities[1].amount is quill.abilities[2].amount is None
        sanctuary = mender.abilities[3].amount
        assert sanctuary and sanctuary.kind == "healing" and sanctuary.pulses == 6
        assert mender.spell_amount.kind == "healing" and mender.spell_amount.total == 90


def test_upgrade_buttons_match_rank_limits() -> None:
    """Check level gates with spare points and ignore clicks where no button exists."""
    from dataclasses import replace

    match = Match(Settings())
    layout = Layout(match.settings.display)
    player = match.view(2).player
    assert [a.slot for a in player.abilities if player.can_upgrade(a)] == ["Q", "W", "E"]
    x, y, w, h = layout.upgrade(3)
    assert not match.step({2: aim((x + w / 2, y + h / 2), "mouse1")}).actions
    assert match.view(2).player.skill_points == 1
    x, y, w, h = layout.upgrade(0)
    match.step({2: aim((x + w / 2, y + h / 2), "mouse1")})
    learned = match.view(2).player
    assert not any(learned.can_upgrade(a) for a in learned.abilities)
    for index, levels in ((0, (1, 3, 5, 7, 9)), (3, (6, 11, 16))):
        ability = player.abilities[index]
        for rank, level in enumerate(levels):
            current = replace(ability, rank=rank)
            assert replace(player, level=level).can_upgrade(current)
            if level > 1:
                assert not replace(player, level=level - 1).can_upgrade(current)
        assert not replace(player, level=18).can_upgrade(replace(ability, rank=len(levels)))


def test_upgrade_grid_and_mana_badges() -> None:
    """Exercise hover, Shift, cost overlays and cooldown changes on all five kits."""
    import pygame

    from moba_env.arena.hud import INK, MANA, Hud
    from moba_env.arena.tooltips import ability_tooltip, rank_rows

    game = Match(Settings())
    layout = Layout(game.settings.display)
    image = pygame.Surface(game.settings.display.size)
    hud = Hud(image, game.terrain)
    initial = game.view(2)
    hud.tray(initial)
    for i, ability in enumerate(initial.player.abilities):
        rect = pygame.Rect(layout.skill(i))
        area = pygame.Rect(rect.right - 20, rect.top, 20, 12)
        assert any(
            image.get_at((x, y))[:3] == MANA
            for x in range(area.left, area.right)
            for y in range(area.top, area.bottom)
        )
        x, y, w, h = layout.upgrade(i)
        assert (image.get_at((x + w // 2, y + h // 2))[:3] != INK) == (
            initial.player.can_upgrade(ability)
        )
    x, y, w, h = layout.upgrade(0)
    cursor = Input("cursor", pixel=(x + w / 2, y + h / 2))
    game.step({2: (cursor,)})
    hud.tooltip(game.view(2))
    assert image.get_at((480, 370))[:3] != (0, 0, 0)
    game.step({2: tap("mouse1")})
    bolt = game.view(2).player.abilities[0]
    assert dict(rank_rows(bolt)) == {
        "Rank": ("1", "2", "3", "4", "5"),
        "Required level": ("1", "3", "5", "7", "9"),
        "Magic damage": ("190", "275", "355", "380", "405"),
        "Cooldown": ("6s", "5.5s", "5s", "4.5s", "4s"),
        "Mana": ("50", "55", "60", "65", "70"),
    }
    assert len(ability_tooltip(bolt, False).lines) < len(ability_tooltip(bolt, True).lines)
    for seat in range(5):
        for skill in game.view(seat).player.abilities:
            rows = rank_rows(skill)
            assert all(len(row.cells) == len(skill.guide.rank_levels) for row in rows)
            assert [r.rank for r in skill.progression] == list(
                range(1, len(skill.guide.rank_levels) + 1)
            )
    gravel, thorn, _, quill, mender = [game.view(i).player.abilities for i in range(5)]
    assert dict(rank_rows(gravel[1]))["Armor"] == ("10", "12.5", "15", "17.5", "20")
    assert dict(rank_rows(thorn[1]))["Minion heal"] == ("8", "11", "14", "17", "20")
    assert dict(rank_rows(thorn[3]))["Missing HP"] == ("20%", "25%", "30%")
    assert dict(rank_rows(quill[1]))["Mana"] == ("40",) * 5
    assert dict(rank_rows(mender[1]))["Healing"] == ("18", "24", "30", "36", "42")


@pytest.mark.parametrize("display", [Display(320, 180), Display(), Display(1280, 720)])
def test_crowded_health_bars_keep_their_owners(display: Display) -> None:
    """Neighbors, hover and panel state cannot move a unit’s health bar."""
    from dataclasses import replace

    from moba_env.arena.controls import pick
    from moba_env.arena.view import Entity

    view = Match(Settings(display=display)).view(2)
    units = []
    for i, (x, y) in enumerate(
        (
            (786, 250),
            (826, 218),
            (811, 219),
            (775, 204),
            (839, 255),
            (803, 250),
            (845, 230),
            (779, 229),
        )
    ):
        point = view.camera.ground((x * display.width / 1280, y * display.height / 720))
        if i < 2:
            unit = replace(
                view.player.champion, position=point, team="red", identity=i + 1, lift=45 * i
            )
        else:
            unit = Entity(i + 1, "minion", "melee", "red", point, i * 10, 100)
        units.append(unit)
    crowd = replace(view, player=replace(view.player, entities=tuple(units)))
    bars = crowd.bar_positions()
    targets = {target.identity: target for target in labels(crowd).units}
    for unit in units:
        center = bars[unit.identity]
        alone = replace(view, player=replace(view.player, entities=(unit,)))
        assert alone.bar_positions()[unit.identity] == center
        assert center[0] == round(view.camera.project(unit.position)[0])
        assert replace(crowd, cursor=center, selected=unit.identity).bar_positions() == bars
        if targets[unit.identity].health_visible:
            assert pick(replace(crowd, cursor=center)) == unit
        assert targets[unit.identity].bar == center
        assert targets[unit.identity].health == unit.fraction
    reversed_view = replace(view, player=replace(view.player, entities=tuple(reversed(units))))
    assert reversed_view.bar_positions() == bars


def test_overlapping_bars_share_the_same_draw_pick_and_label_order() -> None:
    """Only the unobscured bar is readable when two enemies coincide."""
    from dataclasses import replace

    from moba_env.arena.controls import pick

    view = Match(Settings()).view(2)
    first = replace(view.player.champion, identity=11, team="red", position=view.camera.center)
    second = replace(first, identity=12, health=10)
    for units in ((first, second), (second, first)):
        scene = replace(view, player=replace(view.player, entities=units))
        bars = scene.bar_positions()
        assert bars[11] == bars[12]
        assert scene.bar_units[-1] == second
        assert pick(replace(scene, cursor=bars[11])) == second
        assert {t.identity for t in labels(scene).units if t.health_visible} == {12}


@pytest.mark.parametrize("zoom", [0.7, 1.0, 1.65])
def test_health_bar_tracks_ground_hitbox_at_screen_edges(zoom: float) -> None:
    """Clip an offscreen strip naturally while keeping the underlying body clickable."""
    from dataclasses import replace

    from moba_env.arena.controls import pick

    view = Match(Settings()).view(2)
    camera = Camera(Display(), (6000, 6000), zoom)
    for pixel in ((6, 285), (951, 285), (420, 10)):
        target = replace(
            view.player.champion, identity=11, team="red", position=camera.ground(pixel)
        )
        scene = replace(
            view, player=replace(view.player, entities=(target,)), camera=camera, cursor=pixel
        )
        (marker,) = labels(scene).units
        assert marker.bar and marker.bar[0] == pixel[0] and marker.bar[1] < pixel[1]
        assert not marker.health_visible
        assert pick(scene) == target


def test_hover_preserves_health_pixels() -> None:
    """Compare the actual damaged strip before and during a body hover."""
    from dataclasses import replace

    import numpy as np

    from moba_env.arena.controls import hover_target
    from moba_env.arena.nameplates import health_strip
    from moba_env.arena.render import Renderer

    game = Match(Settings())
    view, fog = game.scene(2)
    target = replace(view.player.champion, identity=11, team="red", health=40)
    idle = replace(view, player=replace(view.player, entities=(target,)), cursor=(10, 10))
    hovered = replace(idle, cursor=view.camera.project(target.position, target.size))
    assert hover_target(idle) is None and hover_target(hovered) == target
    display = view.camera.display
    renderer = Renderer(game.terrain, display, 1)
    x, y, width, height = health_strip(target, idle.bar_positions()[11], Layout(display).scale)
    pixels = np.s_[y : y + height, x : x + width]
    shape = (display.height, display.width, 3)
    before = np.frombuffer(renderer.draw(idle, fog), np.uint8).reshape(shape)
    after = np.frombuffer(renderer.draw(hovered, fog), np.uint8).reshape(shape)
    assert np.array_equal(before[pixels], after[pixels])
    assert not np.array_equal(before, after)


def test_rank_card_masks_covered_training_targets() -> None:
    """A covered unit remains in team vision without receiving a visible label."""
    from dataclasses import replace

    view = Match(Settings()).view(2)
    x, y, w, h = Layout(view.camera.display).skill(0)
    position = view.camera.ground((480, 370))
    unit = replace(view.player.champion, position=position)
    scene = replace(view, player=replace(view.player, entities=(unit,)))
    (shown,) = labels(scene).units
    (hidden,) = labels(replace(scene, cursor=(x + w / 2, y + h / 2))).units
    assert shown.health_visible and shown.position_visible
    assert hidden.bar == shown.bar
    assert not hidden.health_visible and not hidden.position_visible


@pytest.mark.parametrize("display", [Display(), Display(1280, 720), Display(1920, 1080)])
def test_minion_health_over_champion_details(display: Display) -> None:
    """Compare the strip with its isolated pixels over a name, a cast and another strip."""
    from dataclasses import replace

    import pygame

    from moba_env.arena.controls import pick
    from moba_env.arena.hud import Hud
    from moba_env.arena.nameplates import health_strip
    from moba_env.arena.view import CastBar, Entity, View

    game = Match(Settings(display=display))
    game.step({})
    camera = Camera(display, (6000, 6000), 1.0)
    view = replace(game.view(2), camera=camera)
    champion = replace(view.player.champion, position=camera.center)
    assert champion.motion
    casting = replace(champion, motion=replace(champion.motion, casting=CastBar("Arc Bolt", 5, 1)))
    image = pygame.Surface(display.size)
    hud = Hud(image, game.terrain)

    def pixels(scene: View, bounds: pygame.Rect) -> bytes:
        """Read the exact painted rectangle against a uniform field."""
        image.fill((43, 61, 58))
        hud.nameplates(scene, list(scene.bar_units), scene.bar_positions())
        return pygame.image.tobytes(image.subsurface(bounds), "RGB")

    teammate = replace(champion, identity=12, seat=1)
    opponent = replace(champion, identity=13, seat=7, team="red")
    for hero, y, minion_team, readable in (
        (champion, 6180, "red", True),
        (casting, 6080, "red", True),
        (champion, 6120, "red", False),
        (opponent, 6120, "red", False),
        (teammate, 6120, "red", True),
        (teammate, 6120, "blue", True),
    ):
        minion = Entity(11, "minion", "melee", minion_team, (6000, y), 42, 100)
        player = replace(view.player, champion=champion, entities=(hero, minion))
        crowd = replace(view, player=player)
        alone = replace(crowd, player=replace(player, entities=(minion,)))
        center = crowd.bar_positions()[minion.identity]
        assert center == alone.bar_positions()[minion.identity]
        strip = pygame.Rect(health_strip(minion, center, Layout(display).scale))
        assert strip.height == round(4 * Layout(display).scale)
        assert (pixels(crowd, strip) == pixels(alone, strip)) == readable
        visible = {unit.identity for unit in labels(crowd).units if unit.health_visible}
        assert (minion.identity in visible) == readable
        if hero == teammate:
            assert hero.identity not in visible
        if readable:
            friendly = minion.team == player.team
            assert pick(replace(crowd, cursor=center), friendly=friendly) == minion


@pytest.mark.parametrize("seat", [2, 7])
def test_enemy_minion_health_over_friendly_wave(seat: int) -> None:
    """Keep the enemy health visible at a three-way overlap from either side."""
    from dataclasses import replace

    from moba_env.arena.controls import pick
    from moba_env.arena.view import Entity

    view = Match(Settings()).view(seat)
    camera = Camera(Display(), (6000, 6000), 1.0)
    teammate = replace(view.player.champion, identity=10, seat=seat - 1, position=camera.center)
    enemy_team = "red" if view.player.team == "blue" else "blue"
    enemy = Entity(11, "minion", "melee", enemy_team, (6000, 6120), 42, 100)
    friendly = replace(enemy, identity=12, team=view.player.team)
    for units in ((enemy, friendly, teammate), (teammate, friendly, enemy)):
        scene = replace(view, camera=camera, player=replace(view.player, entities=units))
        assert {u.identity for u in labels(scene).units if u.health_visible} == {enemy.identity}
        assert pick(replace(scene, cursor=scene.bar_positions()[enemy.identity])) == enemy


def test_ground_fog_stays_on_the_map_during_a_pan() -> None:
    """Track the same terrain pixels across a ten-pixel pan through a fixed sight edge."""
    from dataclasses import replace

    import numpy as np
    import pygame

    from moba_env.arena.fog import sample_fog
    from moba_env.arena.world import Scenery, World

    game = Match(Settings())
    display = game.settings.display
    world = World(game.terrain, display, 1)
    world.scenery = Scenery([])
    view = game.view(2)

    def terrain_row(camera: Camera, boundary: int = 6000) -> np.ndarray:
        """Shade a straight sight edge through the middle of the lane."""
        fog = sample_fog(camera, lambda points: [x < boundary for x, _ in points])
        surface = world.draw(replace(view, camera=camera), fog, [], None)
        return pygame.surfarray.array3d(surface)[:, 270].astype(int)

    camera = Camera(display, (6000, 6000))
    shifted = replace(camera, center=camera.ground((490, 270)))
    original = terrain_row(camera)[400:560]
    panned = terrain_row(shifted)[390:550]
    assert np.abs(original - panned).max() <= 3
    clear = terrain_row(camera, 12000)[400:560]
    assert np.array_equal(original[:20], clear[:20])
    assert original[-20:].mean() < 0.75 * clear[-20:].mean()
    for zoom in (0.7, 1.65):
        terrain_row(replace(camera, zoom=zoom))
    assert np.array_equal(original, terrain_row(camera)[400:560])


def test_fog_transition_is_fixed_to_world_coordinates() -> None:
    """Check both axes, including a change of patch origin and zoom near a corner."""
    from moba_env.arena.fog import sample_fog

    def sight_at(camera: Camera, point: tuple[int, int]) -> int:
        """Read a texture sample at the ground coordinate shared by all cameras."""
        fog = sample_fog(camera, lambda points: [x < 128 and y < 128 for x, y in points])
        scale_x, scale_y, offset_x, offset_y = fog.transform()
        width, height = fog.size
        x = (point[0] * scale_x + offset_x) * width
        y = (point[1] * scale_y + offset_y) * height
        assert x == pytest.approx(int(x) + 0.5)
        assert y == pytest.approx(int(y) + 0.5)
        return fog.texture()[int(y) * width + int(x)]

    cameras = (
        Camera(Display(450, 180), (0, 0), 0.7),
        Camera(Display(), (317, 190), 1.65),
    )
    for camera in cameras:
        edge = sight_at(camera, (128, 128))
        assert 0 < edge < sight_at(camera, (64, 64)) < 255
        assert sight_at(camera, (0, 256)) == 0
    assert sight_at(cameras[0], (128, 128)) == sight_at(cameras[1], (128, 128))


@pytest.mark.parametrize(
    ("name", "kind", "offset"), [("outer", "tower", 31), ("vesper", "champion", 20)]
)
def test_stationary_shadow_during_camera_pan(name: str, kind: str, offset: int) -> None:
    """Follow a patch beside the frozen mesh as the camera moves across the lane."""
    from dataclasses import replace

    import numpy as np
    import pygame

    from moba_env.arena.fog import sample_fog
    from moba_env.arena.view import Entity
    from moba_env.arena.world import Scenery, World

    game = Match(Settings())
    camera = Camera(game.settings.display, (4700, 4700))
    world = World(game.terrain, camera.display, 1)
    world.scenery = Scenery([])
    unit = Entity(10, kind, name, "blue", camera.center, 100, 100)
    view = game.view(2)

    def ground_patch(shift: int, bodies: list[Entity]) -> np.ndarray:
        """Read the same ground just beyond the base, clear of the model itself."""
        moved = replace(camera, center=camera.ground((480 + shift, 270)))
        fog = sample_fog(moved, lambda points: [True] * len(points))
        scene = world.draw(replace(view, camera=moved), fog, bodies, None)
        region = pygame.Rect(480 - shift + offset, 270, 10, 12)
        return pygame.surfarray.array3d(scene.subsurface(region)).astype(int)

    bare = ground_patch(0, [])
    shaded = np.stack([ground_patch(shift, [unit]) for shift in range(-4, 5)])
    assert bare.mean() - shaded.mean() > 10
    assert np.percentile(np.ptp(shaded, axis=0), 95) <= 4
    assert np.array_equal(bare, ground_patch(0, []))


@pytest.mark.parametrize("zoom", [0.7, 1.0, 1.65])
@pytest.mark.parametrize("display", [Display(320, 180), Display(), Display(1440, 640)])
def test_scenery_matches_individual_camera_projections(display: Display, zoom: float) -> None:
    """Preserve padded edges, first-visible order and instance data when batching scenery."""
    from struct import pack

    from moba_env.arena.landscape import Prop
    from moba_env.arena.world import Scenery, placement

    camera = Camera(display, (4700, 4700), zoom)
    width, height = display.size
    points = [
        (-101, 90),
        (width + 99, 50),
        (100, -79),
        (100, height + 179),
        (width + 101, 50),
        (100, -81),
        (100, height + 181),
        (-99, 90),
    ]
    props = [
        Prop("tree" if i % 2 else "rock", camera.ground(pixel), 40 + i, 0.1 * i)
        for i, pixel in enumerate(points)
    ]
    expected: dict[str, bytes] = {}
    for prop in props:
        x, y = camera.project(prop.position)
        if -100 < x < width + 100 and -80 < y < height + 180:
            transform = placement(*prop.position, 0, prop.scale, prop.yaw, prop.team)
            expected.setdefault(prop.model, b"")
            expected[prop.model] += pack("8f", *transform)
    result = Scenery(props).visible(camera)
    assert list(result.items()) == list(expected.items())
