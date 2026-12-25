"""Streaming recordings of physical inputs, with deterministic playback checks."""

from collections.abc import Callable, Generator, Iterator
from typing import TextIO

import msgspec

from .controls import Input
from .match import PRESENTATION, Match, Settings, Step

VERSION = 15


class Header(msgspec.Struct, frozen=True, forbid_unknown_fields=True):
    version: int
    settings: Settings
    presentation: str | None = None


class End(msgspec.Struct, frozen=True, forbid_unknown_fields=True, tag=True):
    ticks: int
    fingerprint: int


class Recorder:
    def __init__(self, stream: TextIO, settings: Settings) -> None:
        """Write the player rules version and camera settings."""
        self._stream = stream
        self._write(Header(VERSION, settings, PRESENTATION))

    def _write(self, row: Header | Step | End) -> None:
        """Append one typed JSON record."""
        self._stream.write(msgspec.json.encode(row).decode() + "\n")

    def record(self, step: Step) -> None:
        """Store eventful ticks, including rejected actions."""
        if any(step.inputs.values()):
            self._write(step)

    def finish(self, match: Match) -> None:
        """Seal even a partial match with its terminal state."""
        self._write(End(match.tick, match.fingerprint()))


def live(
    match: Match, seat: int | None, inputs: list[Input], stream: TextIO | None
) -> Generator[Match, None, None]:
    """Record physical events for every tick until a win or early exit."""
    recorder = Recorder(stream, match.settings) if stream else None
    try:
        yield match
        while not match.outcome:
            step = match.step({seat: tuple(inputs)} if seat is not None else {})
            inputs.clear()
            if recorder:
                recorder.record(step)
            yield match
    finally:
        if recorder:
            recorder.finish(match)


def playback(stream: TextIO, on_step: Callable[[Step], None] | None = None) -> Iterator[Match]:
    """Yield the live reconstruction at every boundary, then verify its final hash."""
    header = msgspec.json.decode(stream.readline(), type=Header)
    if header.version != VERSION:
        raise ValueError(
            f"Expected player recording version {VERSION}. Use bd5bbe2 for v14, 3d5747a for v13, bce2958 for v12, 5a247c9 for v11, e49b1d2 for v10, 97256e1 for v9, 7718417 for v8, 4bc8b01 for v7, ba185b9 for v6, e5b213a for v5, 2a93d61 for v4, 4acb931 for v3, 4c24e89 for v2 or f0dd683 for v1."
        )
    if header.presentation != PRESENTATION:
        raise ValueError(f"Expected presentation {PRESENTATION}")
    match = Match(header.settings)
    yield match
    decoder = msgspec.json.Decoder(Step | End)
    for line in stream:
        row = decoder.decode(line)
        if isinstance(row, End):
            end = row
            while match.tick < end.ticks:
                match.step({})
                yield match
            if (
                match.tick != end.ticks
                or match.fingerprint() != end.fingerprint
                or stream.read().strip()
            ):
                raise ValueError("Recording does not match the terminal state")
            return
        step = row
        while match.tick < step.tick:
            match.step({})
            yield match
        if match.tick != step.tick or match.step(step.inputs).actions != step.actions:
            raise ValueError(f"Different input outcome at tick {step.tick}")
        if on_step:
            on_step(step)
        yield match
    raise ValueError("Expected a complete recording with a final fingerprint")
