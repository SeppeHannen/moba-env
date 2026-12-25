"""Present a fixed-resolution player frame in a resizable SDL window."""

from collections.abc import Iterator
from concurrent.futures import Future, ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
from time import perf_counter, sleep
from typing import Literal

import pygame

from moba_env._core import TICKS_PER_SEC

from .camera import Display, Point
from .controls import KEYS, Input, Inputs, tap
from .fog import Fog
from .match import Match, Settings
from .observations import save
from .render import Renderer
from .view import View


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

    def motion(self, position: tuple[int, int]) -> Point | None:
        """Extend edge scrolling through letterbox margins without accepting clicks there."""
        if not self.bounds:
            return None
        x, y = position
        return self.pixel(
            (
                min(max(x, self.bounds.left), self.bounds.right - 1),
                min(max(y, self.bounds.top), self.bounds.bottom - 1),
            )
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
        pixel = viewport.motion(event.pos)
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
        key = name.removeprefix("left ").removeprefix("right ")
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
        with ThreadPoolExecutor(max_workers=1) as painter:
            renderer = painter.submit(
                Renderer, match.terrain, display, match.settings.visual_seed
            ).result()
            client = Client(screen, seat, inputs, output, renderer, painter)
            try:
                client.play(match, frames)
            finally:
                client.finish()
    finally:
        pygame.display.quit()


def capture(renderer: Renderer, settings: Settings, view: View, fog: Fog, output: Path) -> None:
    """Render the requested boundary independently of fractional window poses."""
    save(settings, view, renderer.draw(view, fog), output)


@dataclass
class Client:
    """Own SDL on the main thread and keep one in-flight frame per window."""

    screen: pygame.Surface
    seat: int
    inputs: list[Input] | None
    output: Path
    renderer: Renderer
    painter: ThreadPoolExecutor
    pending: Future[bytes] | None = None
    saving: Future[None] | None = None
    drawing: int | None = None
    paused: bool = False

    def play(self, match: Match, frames: Iterator[Match]) -> None:
        """Run three presentation opportunities per simulation step, skipping late frames."""
        deadline = perf_counter()
        subdivisions = 60 // TICKS_PER_SEC
        while True:
            for index in range(subdivisions):
                if not self.poll(match):
                    return
                self.present(match, 0.0 if self.paused else index / subdivisions)
                if self.paused:
                    sleep(0.03)
                    deadline = perf_counter()
                    break
                deadline += 1 / (TICKS_PER_SEC * subdivisions)
                sleep(max(0.0, deadline - perf_counter()))
            if self.paused:
                continue
            if match.outcome:
                self.present_final(match)
            # Consume every control batch, including ticks without a drawing opportunity.
            current = next(frames, None)
            while (
                current and not current.outcome and deadline + 1 / TICKS_PER_SEC <= perf_counter()
            ):
                current = next(frames, None)
                deadline += 1 / TICKS_PER_SEC
            if current is None:
                return
            match = current

    def poll(self, match: Match) -> bool:
        """Read physical events after SDL updates the surface, and stop on quit."""
        if self.saving and self.saving.done():
            self.saving.result()
            self.saving = None
        events = pygame.event.get()
        viewport = Viewport(match.settings.display, self.screen.get_rect())
        for event in events:
            if event.type == pygame.QUIT or (
                event.type == pygame.KEYDOWN and event.key == pygame.K_ESCAPE
            ):
                if (
                    event.type != pygame.QUIT
                    and self.inputs is not None
                    and match.view(self.seat).shopping
                ):
                    self.inputs.extend(tap("p"))
                    continue
                return False
            if event.type == pygame.KEYDOWN and event.key == pygame.K_F2:
                if self.saving is None:
                    self.saving = self.painter.submit(
                        capture, self.renderer, match.settings, *match.scene(self.seat), self.output
                    )
            elif self.inputs is None:
                self.spectate(event)
            elif event.type == pygame.WINDOWFOCUSLOST:
                self.inputs.extend(tap("cancel"))
            elif event.type == pygame.WINDOWLEAVE:
                self.inputs.extend(tap("leave"))
            else:
                self.inputs.extend(translate(event, viewport))
        return True

    def spectate(self, event: pygame.event.Event) -> None:
        """Change only the watched seat and playback clock, clearing the old image immediately."""
        if event.type != pygame.KEYDOWN:
            return
        if event.key == pygame.K_SPACE:
            self.paused = not self.paused
        if pygame.K_0 <= event.key <= pygame.K_9:
            self.seat = event.key - pygame.K_0
            self.screen.fill("black")
            pygame.display.flip()

    def present(self, match: Match, fraction: float) -> None:
        """Show the last finished image and request another only when idle."""
        if self.pending and not self.pending.done():
            return
        if self.pending:
            rgb = self.pending.result()
            if self.drawing == self.seat:
                self.blit(match.settings.display, rgb)
        self.drawing = self.seat
        self.pending = self.painter.submit(self.renderer.draw, *match.scene(self.seat), fraction)
        pygame.display.set_caption(
            f"Dawn Basin   /   Seat {self.seat}   /   Tick {match.tick}   /   F2 inspect"
        )

    def blit(self, display: Display, rgb: bytes) -> None:
        """Fit one image into the latest SDL window size."""
        Viewport(display, self.screen.get_rect()).draw(self.screen, rgb)
        pygame.display.flip()

    def present_final(self, match: Match) -> None:
        """Guarantee delivery of the terminal frame once the simulation clock stops."""
        self.finish()
        rgb = self.painter.submit(self.renderer.draw, *match.scene(self.seat)).result()
        self.blit(match.settings.display, rgb)

    def finish(self) -> None:
        """Surface any errors from outstanding rendering or inspection on exit."""
        if self.saving:
            self.saving.result()
        if self.pending:
            self.pending.result()
