"""Generate reproducible review encounters solely through the public player controls."""

from collections.abc import Iterator
from pathlib import Path
from typing import TextIO

from moba_env.arena.baseline import LaneBot
from moba_env.arena.camera import Point
from moba_env.arena.controls import Input, Inputs, aim, tap
from moba_env.arena.layout import Box
from moba_env.arena.match import Match, Settings
from moba_env.arena.recording import Recorder, live
from moba_env.arena.shop import Shop, shop_slot


def learn(key: str) -> Inputs:
    """Spend a skill point through the keyboard."""
    return Input("down", "ctrl"), *tap(key), Input("up", "ctrl")


def travel(match: Match, point: Point) -> Inputs:
    """Walk toward a public landmark using the inset."""
    return aim(match.settings.display.minimap(point, match.terrain.size), "mouse3")


def match_recording(directory: Path) -> None:
    """Keep the original full 5v5 workload separate from targeted demonstrations."""
    game = Match(Settings(), {seat: LaneBot() for seat in range(10)})
    with (directory / "match.jsonl").open("x") as stream:
        for _ in live(game, None, [], stream):
            pass
    if not game.outcome or game.outcome["reason"] != "core_destroyed":
        raise ValueError(f"Expected a core destruction, got {game.outcome}")


def drill(name: str, stream: TextIO, seconds: int) -> Iterator[tuple[Match, dict[int, Inputs]]]:
    """Record each batch after a scenario supplies real controls for that tick."""
    match = Match(Settings(seconds=seconds))
    recorder = Recorder(stream, match.settings)
    while not match.outcome:
        batch: dict[int, Inputs] = {}
        yield match, batch
        step = match.step(batch)
        recorder.record(step)
        for action in step.actions:
            if action.rejected and name != "duel":
                raise ValueError(f"{name} tick {step.tick} seat {action.seat} {action.rejected}")
    recorder.finish(match)


def click(box: Box, button: str = "mouse1") -> Inputs:
    """Aim at the displayed center of a shop control."""
    x, y, width, height = box
    return aim((x + width / 2, y + height / 2), button)


def support(stream: TextIO) -> None:
    """Aim each team's support at a real ally and exercise summoners and wards."""
    for match, batch in drill("support", stream, 4):
        if match.tick == 0:
            for seat, key in ((4, "w"), (9, "e")):
                view = match.view(seat)
                ally = next(u for u in view.player.entities if u.seat == seat - 4)
                batch[seat] = learn(key) + aim(view.camera.project(ally.position), key)
        if match.tick == 8:
            batch[3] = tap("f")
            batch[0] = aim((522, 251), "d")
        if match.tick == 12:
            batch[2] = buy(match, "sentry_ward")
        if match.tick == 16:
            batch[2] = aim((520, 240), "t") + aim((451, 268), "y")
        if match.tick == 32:
            batch[2] = tap("p")
        if match.tick in (35, 40, 45, 50):
            view = match.view(2)
            shop = Shop(match.settings.display, match.terrain, view.player, view.shop)
            if match.tick == 35:
                batch[2] = click(shop.filters["ad"])
            elif match.tick == 40:
                batch[2] = click(shop.filters["attack_speed"])
            elif match.tick == 45:
                batch[2] = click(
                    next(t.box for t in shop.catalog if t.item.identifier == "stormbow")
                )
            else:
                batch[2] = click(
                    next(t.box for t in shop.tree if t.item.identifier == "iron_blade"), "mouse3"
                )


def duel(stream: TextIO) -> None:
    """Meet in mid lane, miss a bolt, reject a recast and knock up the opponent."""
    for match, batch in drill("duel", stream, 36):
        if match.tick == 0:
            batch[0] = learn("e") + travel(match, (5830.0, 5830.0))
            batch[5] = travel(match, (6070.0, 6070.0))
            batch[2] = learn("q") + travel(match, (5550.0, 5550.0))
        if match.tick == 585:
            batch[2] = aim((340, 250), "q") + tap("q")
        if match.tick == 610:
            view = match.view(0)
            victim = next(u for u in view.player.entities if u.seat == 5)
            batch[0] = aim(view.camera.project(victim.position), "e")
        if match.tick == 635:
            view = match.view(0)
            victim = next(u for u in view.player.entities if u.seat == 5)
            batch[0] = aim(view.camera.project(victim.position), "mouse3")
        if match.tick == 638:
            batch[0] = tap("s")


def jungle(stream: TextIO) -> None:
    """Tour both jungles and contest a pit while the normal spawn clock runs."""
    for match, batch in drill("jungle", stream, 1205):
        camps = match.terrain.camps
        if match.tick == 0:
            for i, point in enumerate(camps[:5] + camps[6:11]):
                batch[i] = travel(match, point)
        if match.tick == 1520:
            view = match.view(1)
            guardian = next(u for u in view.player.entities if u.name == "fury_guardian")
            batch[1] = aim(view.camera.project(guardian.position), "f")
        if match.tick == 1530:
            batch[1] = travel(match, match.terrain.fountains["blue"])
        if match.tick == 1600:
            for seat in (0, 5):
                batch[seat] = travel(match, camps[5 if seat == 0 else 11])
        if match.tick == 3950:
            for seat in range(6):
                x, y = match.terrain.pits[0 if seat in (0, 1, 5) else 1]
                batch[seat] = travel(match, (x + 100 * (seat - 2), y + 105 * (seat % 2)))
        if match.tick in (6030, 24030):
            for seat in (0, 1, 5) if match.tick == 6030 else (2, 3, 4):
                view = match.view(seat)
                boss = next(
                    u
                    for u in view.player.entities
                    if u.name == ("ember" if match.tick == 6030 else "titan")
                )
                batch[seat] = aim(view.camera.project(boss.position), "mouse3")


def buy(match: Match, name: str) -> Inputs:
    """Click a catalog item at the fountain."""
    index = next(i for i, item in enumerate(match.terrain.items) if item.identifier == name)
    return tap("p") + click(shop_slot(match.settings.display, index), "mouse3") + tap("p")


def expedition(stream: TextIO) -> None:
    """Bring equipped players to the pits and rally around the surviving champions."""
    for match, batch in drill("expedition", stream, 1370):
        t = match.tick
        if t == 0:
            for i in range(5):
                batch[i] = travel(match, match.terrain.camps[1])
        if t in (1510, 6020, 24010):
            name = {1510: "fury_guardian", 6020: "ember", 24010: "titan"}[t]
            for i in range(10 if t > 1510 else 5):
                v = match.view(i)
                boss = next(u for u in v.player.entities if u.name == name)
                point = v.camera.project(boss.position)
                batch[i] = aim(point, "mouse3")
        if t in (1520, 6030, 24020):
            for i in [1] if t < 6000 else [1, 6]:
                v = match.view(i)
                boss = next(u for u in v.player.entities if u.name == name)
                batch[i] = aim(v.camera.project(boss.position), "f")
        if t in (3700, 22300):
            for i in range(10):
                v = match.view(i)
                x, y = match.terrain.pits[0 if t == 3700 else 1]
                orders = buy(match, "warcleaver") if t > 20000 else ()
                batch[i] = orders + travel(
                    match, (x + 100 * ((i % 5) - 2), y + (150 if i < 5 else -150))
                )
        if t in (2600, 8000):
            for i in range(10):
                batch[i] = travel(match, match.terrain.fountains[match.view(i).player.team])

        if t == 24700:
            for i in range(10):
                if match.view(i).player.champion.health > 0:
                    batch[i] = travel(match, (6000.0, 6000.0))
        if t == 7050:
            batch[2] = travel(match, match.terrain.camps[1])


def vision(stream: TextIO) -> None:
    """Discover a hidden ward with a sentry and attack it through the public pick."""
    for match, batch in drill("vision", stream, 130):
        if match.tick == 0:
            batch[0] = travel(match, (5790.0, 5790.0))
            batch[5] = buy(match, "sentry_ward") + travel(match, (6190.0, 6190.0))
        if match.tick == 600:
            v = match.view(0)
            batch[0] = aim(v.camera.project((6020.0, 5890.0)), "t")
        if match.tick == 620:
            v = match.view(5)
            batch[5] = aim(v.camera.project((6050.0, 6110.0)), "y")
        if match.tick == 640:
            v = match.view(5)
            target = next(u for u in v.player.entities if u.name == "stealth")
            batch[5] = aim(v.camera.project(target.position), "mouse3")
        if match.tick == 755:
            batch[0] = aim((440.0, 263.0), "t")


def tour(stream: TextIO) -> None:
    """Inspect all map regions through the minimap at the two zoom limits and default."""
    for match, batch in drill("tour", stream, 8):
        landmarks = waypoints(match)
        stage, index = divmod(match.tick, len(landmarks))
        if stage >= 3:
            continue
        point = list(landmarks.values())[index]
        for seat in (2, 7):
            zoom: Inputs = ()
            if index == 0 and stage:
                zoom = tap("zoomout" if stage == 1 else "zoomin") * 12
            batch[seat] = zoom + aim(
                match.settings.display.minimap(point, match.terrain.size), "mouse1"
            )


def waypoints(match: Match) -> dict[str, Point]:
    """Label map landmarks from the same geometry the match uses."""
    terrain = match.terrain
    points = {f"{team} fountain": point for team, point in terrain.fountains.items()}
    for name, lane in terrain.lanes.items():
        points.update({f"{name} bend {index}": point for index, point in enumerate(lane)})
    points.update({f"camp {index}": point for index, point in enumerate(terrain.camps)})
    points.update({f"pit {index}": point for index, point in enumerate(terrain.pits)})
    points["river crossing"] = (terrain.size / 2, terrain.size / 2)
    return points


def crossing(stream: TextIO) -> None:
    """Blink through a pit wall, enter brush together and leave team sight again."""
    for match, batch in drill("crossing", stream, 70):
        tick = match.tick
        if tick == 0:
            batch[2] = learn("e") + travel(match, (4200.0, 6880.0))
            batch[7] = travel(match, (4200.0, 7500.0))
        if tick == 800:
            view = match.view(2)
            batch[2] = aim(view.camera.project((4200.0, 7270.0)), "e")
        if tick == 840:
            batch[2] = travel(match, (5000.0, 6200.0))
            batch[7] = travel(match, (5340.0, 6200.0))
        if tick == 1050:
            batch[7] = travel(match, (5050.0, 6160.0))
        if tick == 1120:
            batch[7] = travel(match, (6550.0, 7300.0))


def skirmish(stream: TextIO) -> None:
    """Confirm a shield absorbs a blow and chase the retreating unit with a dash."""
    for match, batch in drill("skirmish", stream, 39):
        tick = match.tick
        if tick == 0:
            batch[0] = learn("q") + travel(match, (5750.0, 5750.0))
            batch[5] = learn("w") + buy(match, "iron_blade") + travel(match, (5900.0, 5900.0))
            batch[1] = learn("q") + travel(match, (5530.0, 5620.0))
        if tick == 600:
            view = match.view(0)
            victim = next(u for u in view.player.entities if u.seat == 5)
            target = view.camera.project(victim.position)
            batch[0] = aim(target, "mouse1") + tap("q") + aim(target, "mouse3")
            batch[5] = tap("w")
        if tick == 635:
            batch[5] = travel(match, (6750.0, 6750.0))
        if tick == 636:
            view = match.view(1)
            victim = next(u for u in view.player.entities if u.seat == 5)
            batch[1] = aim(view.camera.project(victim.position), "q")


def landmarks(match: Match, seat: int) -> dict[str, Point]:
    """Select one of each friendly building by public name for a close-up."""
    player = match.view(seat).player
    return {
        u.name: u.position
        for u in player.entities
        if u.kind in ("tower", "core_tower", "barracks", "core") and u.team == player.team
    }


def lineup(stream: TextIO) -> None:
    """Separate the ten players and center each building with physical camera controls."""
    for match, batch in drill("lineup", stream, 24):
        if match.tick == 0:
            camps = match.terrain.camps
            for seat, point in enumerate(camps[:5] + camps[6:11]):
                batch[seat] = tap("zoomin") * 6 + travel(match, point)
        if match.tick >= 430:
            for seat in (2, 7):
                points = list(landmarks(match, seat).values())
                index = match.tick - 430
                if index < len(points):
                    batch[seat] = aim(
                        match.settings.display.minimap(points[index], match.terrain.size), "mouse1"
                    )


def armory(stream: TextIO) -> None:
    """Buy and sell every item at the fountain using saved passive gold."""
    for match, batch in drill("armory", stream, 1400):
        if 27000 <= match.tick:
            offset = match.tick - 27000
            for index, item in enumerate(reversed(match.terrain.items)):
                seat = index % 10
                start = index // 10 * 20
                if offset == start:
                    batch[seat] = buy(match, item.identifier)
                if offset == start + 10:
                    batch[seat] = tap("p") + tap("1") + tap("p")


def recovery(stream: TextIO) -> None:
    """Push top with two attackers, then stop and watch the barracks rebuild."""
    game = Match(Settings(seconds=1100))
    attackers = {seat: LaneBot("top") for seat in (5, 8)}
    recorder = Recorder(stream, game.settings)
    while not game.outcome:
        batch: dict[int, Inputs] = {}
        if game.tick < 17170:
            for seat, bot in attackers.items():
                if bot.due(seat, game.tick):
                    batch[seat] = bot.decide(game.view(seat), game.terrain)
        if game.tick == 17170:
            batch = {seat: tap("s") for seat in attackers}
        if game.tick == 21920:
            batch[0] = aim(game.settings.display.minimap((800, 2600), game.terrain.size), "mouse1")
        recorder.record(game.step(batch))
    recorder.finish(game)


SCENARIOS = (
    recovery,
    lineup,
    support,
    duel,
    jungle,
    vision,
    expedition,
    crossing,
    skirmish,
    armory,
    tour,
)


def record(directory: Path) -> None:
    """Build fresh, independently replayable scenarios in a new location."""
    directory.mkdir(parents=True, exist_ok=False)
    for scenario in SCENARIOS:
        with (directory / f"{scenario.__name__}.jsonl").open("x") as stream:
            scenario(stream)
    match_recording(directory)
