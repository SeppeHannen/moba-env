"""Present a fixed-resolution player frame in a resizable SDL window."""

from collections.abc import Iterator
from pathlib import Path
from time import perf_counter, sleep
from typing import Literal

import pygame

from moba_env._core import TICKS_PER_SEC

from .camera import Display, Point
from .controls import KEYS, Input, Inputs, tap
from .match import Match
from .observations import inspect


class Viewport:
    """Drawing and pointer picking use the same fitted rectangle."""

    def __init__(self, display: Display, window: pygame.Rect) -> None:
        """Fit the entire match frame into the available window."""
        self.display: Display = display
        self.bounds: pygame.Rect = pygame.Rect((0, 0), display.size).fit(window)

    def pixel(self, position: tuple[int, int]) -> Point | None:
        """Map a window position to a frame pixel, excluding the margins."""
        if not self.bounds.collidepoint(position):
            return None
        x, y = position
        return (
            (x - self.bounds.left) * self.display.width / self.bounds.width,
            (y - self.bounds.top) * self.display.height / self.bounds.height,
        )

    def draw(self, screen: pygame.Surface, rgb: bytes) -> None:
        """Decode at match resolution and scale only the window copy."""
        if not self.bounds:
            screen.fill("black")
            return
        image = pygame.image.frombytes(rgb, self.display.size, "RGB")
        if self.bounds.size != self.display.size:
            image = pygame.transform.smoothscale(image, self.bounds.size)
        if self.bounds != screen.get_rect():
            screen.fill("black")
        screen.blit(image, self.bounds)


def translate(event: pygame.event.Event, viewport: Viewport) -> Inputs:
    """Translate SDL transitions to the same event types as policy actions."""
    if event.type == pygame.MOUSEMOTION:
        pixel = viewport.pixel(event.pos)
        return (Input("cursor", pixel=pixel),) if pixel is not None else ()
    if event.type in (pygame.MOUSEBUTTONDOWN, pygame.MOUSEBUTTONUP) and event.button in (1, 3):
        state: Literal["down", "up"] = "down" if event.type == pygame.MOUSEBUTTONDOWN else "up"
        button = Input(state, f"mouse{event.button}")
        pixel = viewport.pixel(event.pos)
        if pixel is None:
            # A drag can end outside the game. Release without aiming at the border.
            return (button,) if state == "up" else ()
        return Input("cursor", pixel=pixel), button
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
        display = match.settings.display
        screen = pygame.display.set_mode(display.size, pygame.RESIZABLE)
        pygame.mouse.set_visible(False)
        deadline = perf_counter()
        paused = False
        while True:
            events = pygame.event.get()
            # Pumping SDL events also resizes the window surface.
            viewport = Viewport(display, screen.get_rect())
            for event in events:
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
                    inputs.extend(translate(event, viewport))
            pygame.display.set_caption(
                f"Neural Lab   /   Seat {seat}   /   Tick {match.tick}   /   F2 inspect"
            )
            viewport.draw(screen, match.pixels(seat))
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
