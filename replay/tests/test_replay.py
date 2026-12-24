"""Contract checks and a short match crossing a compressed block boundary."""

import asyncio
import base64
import gzip
import unittest
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path
from tempfile import TemporaryDirectory

import msgspec
from replay.adapter import MobaReplay
from replay.declarations import declarations
from replay.export import encode, render
from replay.interface import Frame, Match, Replay, Seat
from replay.timeline import highlights

from moba_env import Engine, recording
from moba_env.llm.config import parse_config
from moba_env.llm.record import FileRecorder
from moba_env.llm.runner import run_match

ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT / "target/release/moba"


@dataclass
class InterruptedReplay:
    metadata: Match

    def frames(self) -> Iterator[Frame]:
        """Simulate an interrupted export that produced no frames."""
        return iter(())


class ReplayTest(unittest.TestCase):
    path: Path
    source: MobaReplay

    @classmethod
    def setUpClass(cls) -> None:
        """Record a short bot match spanning two playback blocks."""
        directory = TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        match = Path(directory.name) / "match"
        config = parse_config("""
            seed = 7
            max_game_secs = 6
            [teams.blue]
            kind = "bot"
            [teams.red]
            kind = "bot"
        """)
        asyncio.run(run_match(config, recorder=FileRecorder(match)))
        cls.path = match / "replay.jsonl"
        cls.source = MobaReplay(cls.path, BINARY)

    def test_browser_declarations_match_the_producer(self) -> None:
        """Require the browser declarations to match the Python contract."""
        path = ROOT / "replay/viewer/contract.d.ts"
        self.assertEqual(
            path.read_text(encoding="utf-8"),
            declarations(),
            "Regenerate the browser contract with python -m replay.declarations",
        )

    def test_missing_tick_fails(self) -> None:
        """Reject an export that ends before its declared final tick."""
        with self.assertRaisesRegex(ValueError, "Expected 121 frames, received 0"):
            encode(InterruptedReplay(self.source.metadata), progress=self.fail)

    def test_metadata_cannot_close_the_script(self) -> None:
        """Ensure embedded text cannot terminate the data script."""
        with TemporaryDirectory() as directory:
            output = Path(directory) / "viewer.html"
            label = "</script><script>unexpected()</script>"
            metadata = msgspec.structs.replace(self.source.metadata, seed=label)
            render(Replay(2, metadata, 100, []), output)
            html = output.read_text()
            self.assertNotIn(label, html)
            self.assertIn(r"\u003c/script>", html)
            self.assertNotIn("{{data}}", html)

    def test_recorder_and_decoder_share_command_types(self) -> None:
        """Check that typed records retain the original command data."""
        rows = list(recording.records(self.path))
        self.assertIsInstance(rows[0], recording.Header)
        self.assertIsInstance(rows[-1], recording.End)
        orders = [
            entry.command
            for row in rows
            if isinstance(row, recording.Commands)
            for entry in row.entries
        ]
        self.assertTrue(any(isinstance(order, recording.Push) for order in orders))
        for row, raw in zip(rows, self.path.read_bytes().splitlines(), strict=True):
            self.assertEqual(
                msgspec.json.decode(msgspec.json.encode(row)), msgspec.json.decode(raw)
            )

    def test_file_errors_include_line_and_field(self) -> None:
        """Require invalid input to identify the offending line and field."""
        with TemporaryDirectory() as directory:
            path = Path(directory) / "invalid.jsonl"
            path.write_bytes(
                self.path.read_bytes().splitlines()[0]
                + b'\n{"type":"commands","entries":[],"tick":"one"}\n'
            )
            with self.assertRaisesRegex(ValueError, r"invalid.jsonl:2: .*tick"):
                list(recording.records(path))

    def test_boundary_states_and_random_access(self) -> None:
        """Compare frames around a block boundary with a live simulation."""
        progress: list[int] = []
        data = encode(self.source, progress=progress.append)
        self.assertEqual(progress, [100, 121])
        self.assertEqual(data.schema, 2)
        self.assertEqual(len(data.blocks), 2)
        engine = Engine(7, max_game_secs=6, bot_seats=range(10))
        for tick in (0, 1, 99, 100, 120):
            engine.advance(tick - engine.tick)
            block, offset = divmod(tick, data.frames_per_block)
            raw = gzip.decompress(base64.b64decode(data.blocks[block]))
            frame = msgspec.json.decode(raw, type=list[Frame])[offset]
            self.assertEqual(frame.tick, tick)
            self.assertEqual({team.side for team in frame.teams}, {"blue", "red"})
            self.assertEqual(set(frame.players), set(range(10)))
            for number, player in frame.players.items():
                observation = engine.observe(number)
                self.assertEqual(player.seat, observation["seat"])
                self.assertEqual(data.match.seats[number].side, observation["team"])
                champion = observation["me"]
                self.assertEqual(player.position, tuple(champion["pos"]))
                self.assertEqual(player.mana, champion["mana"])
                self.assertEqual(player.skills["Q"].cooldown_seconds, champion["cooldowns_secs"][0])
                self.assertEqual(player.skills["R"].rank, champion["ranks"][3])
                self.assertEqual(player.skills["F"].cooldown_seconds, champion["spell_cd_secs"])

    def test_mismatch_refused(self) -> None:
        """Reject a recording with an incorrect state hash."""
        with TemporaryDirectory() as directory:
            path = Path(directory) / "diverged.jsonl"
            lines = self.path.read_bytes().splitlines()
            snapshot = msgspec.json.decode(lines[1], type=recording.Snapshot)
            snapshot.hash ^= 1
            lines[1] = msgspec.json.encode(snapshot)
            path.write_bytes(b"\n".join(lines))
            with self.assertRaisesRegex(ValueError, "verification failed"):
                MobaReplay(path, BINARY)

    def test_highlights_seek_to_first_post_event_frame(self) -> None:
        """Check that highlights show the first frame containing the event’s effects."""
        seats = {7: Seat(7, "A", "mid", "blue", []), 3: Seat(3, "B", "top", "red", [])}
        events = [
            recording.Event(2, recording.ChampionKilled(victim=3, killer=7, assists=[])),
            recording.Event(2, recording.ObjectiveKilled(team="red", objective="ember", by=3)),
        ]
        kill, objective = highlights(events, seats)
        self.assertEqual((kill.tick, kill.seat, kill.kind), (3, 7, "kill"))
        self.assertEqual((objective.tick, objective.seat, objective.kind), (3, 3, "objective"))
