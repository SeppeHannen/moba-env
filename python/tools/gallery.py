"""Generate inspectable player evidence and fail when content is missing."""

import argparse
import json
from dataclasses import asdict, dataclass
from html import escape
from pathlib import Path

import numpy as np
import pygame
from encounters import SCENARIOS, landmarks, record, waypoints

from moba_env._core import TICKS_PER_SEC, Engine
from moba_env.arena.icons import Icons
from moba_env.arena.match import PRESENTATION, Match
from moba_env.arena.recording import playback
from moba_env.arena.spells import SPELLS
from moba_env.arena.world import ASSETS


@dataclass(frozen=True)
class Shot:
    recording: str
    seat: int
    tick: int
    frames: int = 1


def inventory() -> set[str]:
    """Cross-check the static catalog against icon, effect and model assets."""
    engine = Engine(1, player_controls=True)
    catalog = engine.catalog()
    champions = {c["name"] for c in catalog["champions"]}
    spells = {a["name"] for c in catalog["champions"] for a in c["abilities"]}
    spells.update(s["name"].title() for s in catalog["summoners"])
    items = {item["id"] for item in catalog["items"]}
    icons = Icons()
    missing = (champions | items | spells) - icons.tiles.keys()
    if missing or spells != SPELLS.keys():
        raise ValueError(f"Missing icons {missing}, unmatched spells {spells ^ SPELLS.keys()}")
    buildings = {s["kind"].get("tier", s["kind"]["type"]) for s in engine.observe(0)["structures"]}
    models = champions | buildings | set(engine.terrain()["models"])
    with np.load(ASSETS / "figures.npz") as meshes:
        missing = models - set(meshes.files)
        shapes = {meshes[k].tobytes() for k in meshes.files}
        if missing or len(shapes) != len(meshes.files):
            raise ValueError(f"Missing {missing} or duplicate model exports")
    with np.load(ASSETS / "motion.npz") as clips:
        actions = {
            "idle",
            "walk",
            "attack",
            "cast",
            "hurt",
            "stun",
            "dash",
            "recall",
            "death",
            "spawn",
        }
        actions.update(
            f"{hero}_{name}" for hero in champions for name in ("walk", "attack", "cast")
        )
        actions.update(f"{name}_attack" for name in ("melee", "caster", "siege", "super"))
        if actions != set(clips.files) or any(
            c.shape != (21, 9, 4, 4) or not np.isfinite(c).all() or np.allclose(c[0], c)
            for c in clips.values()
        ):
            raise ValueError("Missing or static pose data")
    if len({pygame.image.tobytes(i, "RGB") for i in icons.tiles.values()}) != len(icons.tiles):
        raise ValueError("Duplicate icon art")
    return spells | models | items


def check_event(name: str, match: Match) -> None:
    """Require the defining public state of each deliberately staged encounter."""
    tick = match.tick
    if name == "crossing" and tick in (800, 801, 1030, 1100, 1320):
        visible = any(u.seat == 2 for u in match.view(7).player.entities)
        if visible != (tick in (801, 1100)):
            raise ValueError(f"Unexpected pit or brush visibility at {tick}")
    if name == "vision" and tick in (601, 621, 730, 756, 2557):
        revealed = any(u.name == "stealth" for u in match.view(5).player.entities)
        if revealed != (tick in (621, 756)):
            raise ValueError(f"Unexpected ward sight at {tick}")
    if name == "duel" and 636 <= tick <= 646:
        player = match.view(0).player
        if player.champion.winding_up != (tick < 639) or any(
            c.action == "strike" and c.actor == player.champion.identity for c in player.recent
        ):
            raise ValueError("Canceled wind-up must have no contact")
    if name == "duel" and tick == 623 and match.view(5).player.champion.lift <= 0:
        raise ValueError("Expected airborne victim")
    if name == "duel" and tick == 586 and not match.view(2).feedback:
        raise ValueError("Expected the recast to be rejected")
    if (
        name == "jungle"
        and tick == 1575
        and not any(u.motion and u.motion.resetting for u in match.view(1).player.entities)
    ):
        raise ValueError("Expected a visible leash reset")
    if name == "expedition" and tick == 24800:
        view = match.view(4)
        if not any(
            u.motion and u.motion.boosted and view.on_screen(u) for u in view.player.entities
        ):
            raise ValueError("Expected an empowered minion inside the camera")
    if name == "match" and match.outcome and match.outcome["reason"] != "core_destroyed":
        raise ValueError("Expected the complete game to reach core destruction")
    if (
        name == "match"
        and tick == 2297
        and not any(
            c.action == "release" and c.body == "building" and c.tick == tick and c.counterpart
            for c in match.view(1).player.recent
        )
    ):
        raise ValueError("Expected a visible tower shot")
    if name == "match" and tick == 3490:
        effects = match.view(2).player.effects
        if not any(
            e.kind == "projectile" and e.team == "red" and e.owner is None and e.spell is None
            for e in effects
        ):
            raise ValueError("Expected the incoming shot to conceal its unseen caster and spell")
    required = RESOLUTIONS.get((name, tick))
    if required:
        seat, actions = required
        view = match.view(seat)
        actual = {
            c.action
            for c in view.player.recent
            if c.tick == tick and view.scene_pixel(view.camera.project(c.origin))
        }
        if actions - actual:
            raise ValueError(f"Missing visible cues in {name} at {tick}: {actions - actual}")


RESOLUTIONS = {
    ("skirmish", 608): (0, {"empowered", "absorb", "strike"}),
    ("skirmish", 637): (1, {"Lunge"}),
    ("expedition", 1609): (3, {"death"}),
    ("expedition", 6276): (0, {"death"}),
    ("expedition", 24684): (0, {"death"}),
    ("match", 31633): (0, {"death"}),
    ("recovery", 21984): (0, {"spawn"}),
    ("match", 1480): (2, {"last_hit", "gold"}),
}


class Gallery:
    def __init__(self, output: Path) -> None:
        """Reserve an empty gallery separate from recordings and application state."""
        self.output = output
        self.entries: dict[str, Shot] = {}
        self.output.mkdir(parents=True, exist_ok=False)
        self.active: list[Shot] = []

    def capture(self, match: Match, recording: str, seat: int, label: str, frames: int = 1) -> None:
        """Register a named event with its original seat, recording and tick."""
        if label not in self.entries:
            shot = Shot(recording, seat, match.tick, frames)
            self.entries[label] = shot
            self.active.append(shot)

    def discover(self, match: Match, recording: str, seat: int) -> None:
        """Find spells by actual release and models by their on-screen anchors."""
        view = match.view(seat)
        player = view.player
        for u in player.entities:
            if u.name not in self.entries and view.on_screen(u):
                self.capture(match, recording, seat, u.name)
        for cue in player.recent:
            if cue.action not in SPELLS or cue.action in self.entries or match.tick - cue.tick > 4:
                continue
            actor = next((u for u in player.entities if u.identity == cue.actor), None)
            if actor and actor.seat is not None and actor.team == player.team:
                camera = match.view(actor.seat)
                if camera.scene_pixel(camera.camera.project(cue.origin)):
                    self.capture(match, recording, actor.seat, cue.action, 16)

    def save(self, match: Match, recording: str) -> None:
        """Write each sampled seat once, including overlapping clip requests."""
        self.active = [s for s in self.active if match.tick < s.tick + s.frames]
        for seat in sorted({s.seat for s in self.active}):
            surface = pygame.image.frombytes(match.pixels(seat), match.settings.display.size, "RGB")
            pygame.image.save(surface, str(self.output / f"{recording}-{seat}-{match.tick}.png"))

    def closeups(self, match: Match) -> None:
        """Center champions and structures instead of counting a distant glimpse."""
        if match.tick == 405:
            for seat in range(10):
                player = match.view(seat).player
                label = player.champion.name
                if player.team == "red":
                    label += " · red"
                self.capture(match, "lineup", seat, label)
        if match.tick >= 431:
            for seat in (2, 7):
                view = match.view(seat)
                for name, position in landmarks(match, seat).items():
                    if all(
                        abs(a - b) < 0.01 for a, b in zip(view.camera.center, position, strict=True)
                    ):
                        self.capture(
                            match,
                            "lineup",
                            seat,
                            name if view.player.team == "blue" else name + " · red",
                        )

    def purchases(self, match: Match) -> None:
        """Require a matching inventory addition and a successful sale for each item."""
        if match.tick < 27001 or match.tick % 10 != 1:
            return
        for seat in range(10):
            view = match.view(seat)
            if view.last is None or view.last.tick != match.tick - 1:
                continue
            if view.last.action == "buy":
                item = view.player.items[0]
                if not item:
                    raise ValueError("Missing purchased item")
                self.capture(match, "armory", seat, item)
            if view.last.action == "sell" and view.player.items[0]:
                raise ValueError("Item still held after sale")

    def replay(self, path: Path) -> None:
        """Collect evidence and run the terminal fingerprint check for one recording."""
        name = path.stem
        with path.open() as stream:
            for match in playback(stream):
                check_event(name, match)
                if name == "lineup":
                    self.closeups(match)
                if name == "armory":
                    self.purchases(match)
                if name == "tour" and match.tick:
                    points = waypoints(match)
                    stage, index = divmod(match.tick - 1, len(points))
                    if stage < 3:
                        for seat in (2, 7):
                            view = match.view(seat)
                            label = list(points)[index]
                            if any(
                                abs(a - b) > 0.01
                                for a, b in zip(view.camera.center, points[label], strict=True)
                            ):
                                raise ValueError(f"Missed {label}")
                            self.capture(
                                match,
                                name,
                                seat,
                                f"{label} · {view.player.team} ×{view.camera.zoom:.2f}",
                            )
                if (
                    name == "match"
                    and match.tick % 4 == 0
                    and not set(SPELLS).issubset(self.entries)
                ):
                    for side in (2, 7):
                        self.discover(match, name, side)
                if name == "match" and match.tick % 120 == 0:
                    for seat in range(10):
                        self.discover(match, name, seat)
                if name == "jungle" and match.tick in (1501, 1521, 3100, 6040, 24040):
                    for seat in range(10):
                        self.discover(match, name, seat)
                if name == "support" and match.tick in (1, 9, 18):
                    for seat in range(10):
                        self.discover(match, name, seat)
                for seat, label, length in MOMENTS.get((name, match.tick), ()):
                    self.capture(match, name, seat, label, length)
                if match.outcome and name == "match":
                    for seat in range(10):
                        self.capture(match, name, seat, f"Final · seat {seat}")
                if self.active:
                    self.save(match, name)
        if any(s.tick + s.frames - 1 > match.tick for s in self.active):
            raise ValueError(f"Truncated clip in {path}")
        self.active.clear()

    def write(self, expected: set[str]) -> None:
        """Link every frame to its replay and publish gaps alongside the contact sheet."""
        missing = sorted(expected - self.entries.keys())
        engine = Engine(1)
        terrain = engine.terrain()
        catalog = engine.catalog()
        report = {
            "presentation": PRESENTATION,
            "content": {
                "models_and_spells": sorted(expected - {item["id"] for item in catalog["items"]}),
                "items": [item["id"] for item in catalog["items"]],
                "walls": len(terrain["walls"]),
                "brush": len(terrain["bushes"]),
                "lanes": len(terrain["lanes"]),
                "structures": len(engine.observe(0)["structures"]),
                "camps": len(catalog["camps"]),
                "pits": len(catalog["objectives"]),
                "fountains": len(catalog["fountains"]),
            },
            "missing": missing,
            "entries": {key: asdict(s) for key, s in self.entries.items()},
        }
        (self.output / "coverage.json").write_text(json.dumps(report, indent=2) + "\n")
        cards = []
        for label, s in sorted(self.entries.items()):
            prefix = f"{s.recording}-{s.seat}-"
            cards.append(
                f'<figure><a href="{prefix}{s.tick}.png"><img loading="lazy" src="{prefix}{s.tick}.png" data-prefix="{prefix}" data-tick="{s.tick}" data-count="{s.frames}"></a><figcaption>{escape(label)} · {s.recording} · seat {s.seat} · tick {s.tick}</figcaption></figure>'
            )
        html = PAGE.replace("GALLERY", "\n".join(cards)).replace(
            "INTERVAL", str(1000 // TICKS_PER_SEC)
        )
        (self.output / "index.html").write_text(html)
        print(self.output / "index.html", len(cards), "entries")
        if missing:
            raise ValueError(f"Missing gameplay evidence for {missing}")


MOMENTS = {
    ("crossing", 790): [(2, "Blink across the pit wall", 27), (7, "New opponent in sight", 27)],
    ("crossing", 1030): [(7, "Hidden by brush", 1)],
    ("crossing", 1100): [(7, "Inside the same brush", 1)],
    ("crossing", 1320): [(7, "Team sight lost", 1)],
    ("skirmish", 596): [(0, "Empowered attack", 25), (5, "Shield absorption", 25)],
    ("skirmish", 631): [(1, "Pursuit", 22)],
    ("match", 1246): [(2, "Simultaneous shots", 24)],
    ("match", 1464): [(2, "Contested last hit", 32)],
    ("match", 2290): [(1, "Under tower fire", 25)],
    ("match", 31622): [(0, "Barracks falls", 24)],
    ("recovery", 21974): [(0, "Barracks returns", 23)],
    ("match", 27300): [(2, "Super wave", 20)],
    ("match", 32720): [(2, "Seven champions", 31)],
    ("jungle", 1567): [(1, "Leash reset", 33)],
    ("vision", 614): [(5, "Sentry reveal", 25)],
    ("vision", 640): [(5, "Clear the ward", 83)],
    ("vision", 2549): [(0, "Ward expiry", 16)],
    ("expedition", 1598): [(3, "Fury buff", 24)],
    ("expedition", 7603): [(2, "Guardian respawn", 14)],
    ("expedition", 6263): [(0, "Ember falls", 27)],
    ("expedition", 24671): [(0, "Titan blessing", 27)],
    ("expedition", 24800): [(4, "Strengthened wave", 21)],
    ("duel", 584): [(2, "Miss and cooldown rejection", 22)],
    ("duel", 609): [(0, "Charge and landing", 30), (5, "Victim view", 30)],
    ("duel", 634): [(0, "Canceled wind-up", 13)],
    ("support", 33): [(2, "Armory", 1)],
    ("support", 41): [(2, "Attack damage and speed", 1)],
    ("support", 51): [(2, "Credit toward Stormbow", 1)],
    ("skirmish", 603): [(0, "Inspect a shielded enemy", 1)],
    ("match", 1500): [(2, "Mid wave", 40)],
    ("match", 10500): [(4, "Bot lane", 1)],
    ("match", 800): [(0, "Top lane", 1)],
    ("match", 32667): [(2, "Core siege", 14)],
    ("jungle", 1521): [(1, "Smite and retreat", 40)],
    ("jungle", 6030): [(1, "Ember contest", 40)],
    ("jungle", 24030): [(2, "Titan fight", 40)],
}
PAGE = """<!doctype html><meta charset="utf-8"><title>Dawn Basin • Player evidence</title>
<style>body{background:#0b1521;color:#e0eaf4;font:15px system-ui;margin:2vw}h1{color:#ffd590}main{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,400px),1fr));gap:18px}figure{background:#14263a;margin:0}img{width:100%}figcaption{padding:10px}</style>
<h1>Dawn Basin · player evidence</h1><p>Hover to play at normal speed. Click to inspect the first frame. <a style="color:#7fe4cf" href="coverage.json">Coverage report</a></p>
<main>GALLERY</main><script>
for(const img of document.images){
 const {prefix,tick,count}=img.dataset;
 if(+count===1)continue;
 let timer;
 img.onmouseenter=()=>{let i=0;timer=setInterval(()=>{img.src=prefix+(+tick+(++i%count))+".png"},INTERVAL)};
 img.onmouseleave=()=>{clearInterval(timer);img.src=prefix+tick+".png"};
}
</script>"""


def main() -> None:
    """Build the recordings if requested and inspect them through the production renderer."""
    parser = argparse.ArgumentParser()
    parser.add_argument("recordings", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    expected = inventory()
    if args.record:
        record(args.recordings)
    gallery = Gallery(args.output)
    for name in [scenario.__name__ for scenario in SCENARIOS] + ["match"]:
        gallery.replay(args.recordings / f"{name}.jsonl")
    gallery.write(expected)


if __name__ == "__main__":
    main()
