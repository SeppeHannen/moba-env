from collections.abc import Iterable
from typing import Literal, TypedDict, final

__version__: str

# Stub-only: `Engine.outcome` returns a plain dict of this shape.
class _Outcome(TypedDict):
    winner: Literal["blue", "red"] | None
    reason: Literal["core_destroyed", "time_cap"]
    tick: int

@final
class Engine:
    """A match on the standard map under the default balance.

    Seats listed in `bot_seats` are played by scripted bots inside `advance`; the
    others hold until told otherwise.
    """

    def __init__(
        self,
        seed: int,
        *,
        max_game_secs: int = 2400,
        bot_seats: Iterable[int] = (),
        bot_decide_every_ticks: int = 10,
    ) -> None: ...
    @property
    def tick(self) -> int:
        """Ticks played so far."""
    @property
    def game_secs(self) -> float:
        """Game time in seconds: the tick over the tick rate, so one tick reads 0.05."""
    @property
    def outcome(self) -> _Outcome | None:
        """`None` while the game runs; once it has ended, its winner, reason, and tick."""
    def advance(self, ticks: int) -> int:
        """Plays up to `ticks` ticks and returns how many it played.

        Fewer when the game ends first. Each tick the bots due decide, then the game ticks.
        Other threads run meanwhile (the GIL is released), but this engine stays borrowed: a
        thread that uses it before `advance` returns gets a `RuntimeError`.
        """
    def state_hash(self) -> int:
        """Fingerprint of all simulation state: equal for two games that would play on alike."""

def bot_match_hash(seed: int, decide_every_ticks: int = 10) -> int:
    """The final state hash of the all-bot match the Rust `run_bot_match` plays for `seed`.

    The GIL is released while the match plays.
    """
