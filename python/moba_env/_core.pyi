"""The moba-core engine as a Python extension module.

The wire format. Everything `Engine` returns is plain Python data (dicts, lists, str,
int, float, bool, None) laid out by one rule, the same for observations, events, and
outcomes:

- Each Rust view struct crosses field for field, its keys the Rust field names.
- A position (`Vec2`) is `[x, y]`; a seat is an int from 0 to 9 (0 to 4 Blue, 5 to 9
  Red, roles top, jungle, mid, bot, support in that order); a team is `"blue"` or
  `"red"`.
- An enum without data is its variant name in snake_case (`"time_cap"`, `"melee"`);
  one with data is a dict whose `"type"` is the snake_case variant name, alongside its
  fields. A tuple variant's payload is named for its meaning: `slow` and `shield`
  statuses carry `amount`; `mods`, `haste_buff`, and `titan_blessing` carry `mods`.
- An ability slot is `"Q"`, `"W"`, `"E"`, or `"R"`; per-slot lists (`ranks`,
  `cooldowns_secs`) are in that order.
- An inventory slot is `None` or `{"item": <snake_case item id>, "count": n}`;
  champions are snake_case (`"gravel"`); camps are their landmark names
  (`"blue haste camp"`).
- Every number the engine keeps as a 32-bit float reads as its shortest decimal
  (`0.05`, not `0.05000000074505806`); times are in seconds.
- Unit ids in observations and commands are the observing team's own ids: stable for
  the match, different between the teams, and saying nothing about units the team has
  not seen.
"""

from collections.abc import Iterable
from typing import Any, Literal, TypedDict, final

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
    def observe(self, seat: int, since: int = 0) -> dict[str, Any]:
        """What `seat` sees now: the Rust `SeatObservation` under the wire rule.

        Its keys: `seat`, `team`, `role`, `tick`, `game_secs`, `me` (the seat's own
        champion in full, its standing order shaped as the command that sets it),
        `allies`, `enemies` (those the team sees), `units` (the team's minions and
        wards, and the enemy minions and wards and neutral monsters it sees), `structures`
        (all 30), `objectives` (Ember, then Titan), `score`, and the `announcements`
        (`{"tick", "event"}`) and team `pings` recorded at or after tick `since`.
        Every seat can be observed, bots' included. `seat` outside 0 to 9 or a negative
        `since` raises `ValueError`.
        """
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
