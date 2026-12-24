"""SDL input and presentation. The surface shown is exactly the policy image."""

from collections.abc import Iterator
from pathlib import Path
from time import perf_counter, sleep
from typing import Literal

import pygame

from moba_env._core import TICKS_PER_SEC

from .controls import KEYS, Input, Inputs, tap
from .match import Match
from .observations import inspect


def translate(event: pygame.event.Event) -> Inputs:
    """Translate SDL transitions to the same event types as policy actions."""
    if event.type == pygame.MOUSEMOTION:
        return (Input("cursor", pixel=event.pos),)
    if event.type in (pygame.MOUSEBUTTONDOWN, pygame.MOUSEBUTTONUP) and event.button in (1, 3):
        state: Literal["down", "up"] = "down" if event.type == pygame.MOUSEBUTTONDOWN else "up"
        return Input("cursor", pixel=event.pos), Input(state, f"mouse{event.button}")
    if event.type == pygame.MOUSEWHEEL and event.y:
        return tap("zoomin" if event.y > 0 else "zoomout")
    if event.type in (pygame.KEYDOWN, pygame.KEYUP):
        name = pygame.key.name(event.key)
        key = "ctrl" if name in ("left ctrl", "right ctrl") else name
        if key in KEYS:
            return (Input("down" if event.type == pygame.KEYDOWN else "up", key),)
    return ()


def show(frames: Iterator[Match], seat: int, inputs: list[Input] | None, output: Path) -> None:
    """Play at the simulation clock, dropping only presentation frames when late."""
    match = next(frames)
    pygame.display.init()
    try:
        screen = pygame.display.set_mode(match.settings.display.size)
        pygame.mouse.set_visible(False)
        deadline = perf_counter()
        paused = False
        while True:
            for event in pygame.event.get():
                if event.type == pygame.QUIT or (
                    event.type == pygame.KEYDOWN and event.key == pygame.K_ESCAPE
                ):
                    return
                if event.type == pygame.KEYDOWN and event.key == pygame.K_F2:
                    inspect(match, seat, output)
                elif inputs is None:
                    if event.type == pygame.KEYDOWN and event.key == pygame.K_SPACE:
                        paused = not paused
                        deadline = perf_counter()
                    if event.type == pygame.KEYDOWN and pygame.K_0 <= event.key <= pygame.K_9:
                        seat = event.key - pygame.K_0
                elif event.type == pygame.WINDOWFOCUSLOST:
                    inputs.extend(Input("up", key) for key in KEYS)
                else:
                    inputs.extend(translate(event))
            pygame.display.set_caption(
                f"Neural Lab   /   Seat {seat}   /   Tick {match.tick}   /   F2 inspect"
            )
            screen.blit(
                pygame.image.frombytes(match.pixels(seat), screen.get_size(), "RGB"), (0, 0)
            )
            pygame.display.flip()
            if paused:
                sleep(0.03)
                continue
            deadline += 1 / TICKS_PER_SEC
            sleep(max(0.0, deadline - perf_counter()))
            current = next(frames, None)
            if current is None:
                return
            match = current
            while deadline + 1 / TICKS_PER_SEC <= perf_counter() and not match.outcome:
                current = next(frames, None)
                if current is None:
                    return
                match = current
                deadline += 1 / TICKS_PER_SEC
    finally:
        pygame.display.quit()
