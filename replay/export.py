"""Build the offline viewer from a typed spectator stream."""

import base64
import gzip
from collections.abc import Callable
from itertools import islice
from pathlib import Path

import msgspec

from .interface import Replay, ReplaySource

VIEWER = Path(__file__).parent / "viewer"
FRAMES_PER_BLOCK = 100


def encode(source: ReplaySource, *, progress: Callable[[int], None]) -> Replay:
    """Encode a contiguous sequence of ticks into independent seekable blocks."""
    blocks: list[str] = []
    count = 0
    source_frames = iter(source.frames())
    while frames := list(islice(source_frames, FRAMES_PER_BLOCK)):
        for frame in frames:
            if frame.tick != count:
                raise ValueError(f"Expected tick {count}, received {frame.tick}")
            count += 1
        raw = msgspec.json.encode(frames)
        blocks.append(base64.b64encode(gzip.compress(raw, compresslevel=2, mtime=0)).decode())
        progress(count)
    expected = source.metadata.last_tick + 1
    if count != expected:
        raise ValueError(f"Expected {expected} frames, received {count}")
    return Replay(2, source.metadata, FRAMES_PER_BLOCK, blocks)


def render(data: Replay, output: Path) -> None:
    """Write a standalone document with script-safe embedded data."""
    html = (VIEWER / "index.html").read_text(encoding="utf-8")
    for name in ("style.css", "terrain.js", "viewer.js"):
        html = html.replace("{{" + name + "}}", (VIEWER / name).read_text(encoding="utf-8"))
    payload = msgspec.json.encode(data).decode().replace("<", "\\u003c")
    output.write_text(html.replace("{{data}}", payload), encoding="utf-8")
