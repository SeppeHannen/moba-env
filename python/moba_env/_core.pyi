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
    def issue(self, seat: int, command: dict[str, Any], *, source: str = "agent") -> str | None:
        """Issues `command` for `seat`'s champion.

        Returns `None` when it is accepted, else why it was refused, in snake_case
        (`"not_enough_gold"`, `"not_visible"`, ...); a refused command changes nothing.
        Either way it enters the command log under `source`, any string. A seat a bot
        plays cannot be commanded: that raises `ValueError`.

        A command is a dict with a `"type"`; standing orders and actions share one
        namespace. A standing order replaces the previous one and is carried out every
        tick until replaced or done; an action happens now.

        Standing orders:
            {"type": "hold"}
            {"type": "move_to", "point": [x, y]}
            {"type": "attack_unit", "target": id, "cast": ["Q", ...]}  (`cast` optional)
            {"type": "attack_move", "point": [x, y]}
            {"type": "farm", "lane": lane}
            {"type": "push", "lane": lane}
            {"type": "clear_camp", "camp": "blue haste camp"}
            {"type": "take_objective", "objective": "ember" | "titan"}
            {"type": "follow", "ally": seat}
            {"type": "retreat"}

        Actions:
            {"type": "cast", "ability": "Q"}  (plus `"unit": id` or `"point": [x, y]`,
                                               not both, as the ability aims)
            {"type": "flash", "point": [x, y]}
            {"type": "smite", "target": id}
            {"type": "heal"}
            {"type": "recall"}
            {"type": "buy", "item": "iron_blade"}
            {"type": "sell", "item": "iron_blade"}
            {"type": "use_potion"}
            {"type": "level_up", "ability": "Q"}
            {"type": "place_ward", "point": [x, y], "kind": "stealth" | "sentry"}
            {"type": "ping", "point": [x, y],
             "kind": "danger" | "on_my_way" | "assist" | "objective"}

        `point` is a list (or tuple) of two finite numbers; `lane` is `"top"`, `"mid"`,
        or `"bot"`; an ability is `"Q"`, `"W"`, `"E"`, or `"R"`; an item is its
        snake_case id; a camp is its landmark name; `id` is a unit id as this seat's
        observations show it; `seat` is an int from 0 to 9.
        A `command` that is not a dict raises `TypeError`. Anything wrong inside one
        (an unknown type, a missing or unknown key, a value of the wrong type or out of
        range, an unknown name, a non-finite point) raises `ValueError` with a short
        message naming the key, such as `push: lane must be "top", "mid", or "bot",
        got "jungle"`.
        """
    def events(self, since_index: int = 0) -> list[dict[str, Any]]:
        """Every event of the match from the `since_index`-th on, in order.

        Each is `{"tick", "event"}`, the event a dict tagged by `"type"`:
        `champion_killed` (`victim`, `killer`, `assists`), `structure_destroyed`
        (`team`, `kind`, `by`), `objective_spawned` (`objective`), `objective_killed`
        (`objective`, `team`, `by`), `barracks_respawned` (`team`, `lane`), and
        `game_over` (`outcome`). Seats are ints; `killer` and `by` may be `None`.
        Pass the length of everything read so far to get only what is new.
        """
    def drain_command_log(self) -> list[dict[str, Any]]:
        """Every command issued since the last drain, in issue order, then forgets them.

        Each is `{"tick", "seat", "source", "command", "result"}`: the tick it was
        issued on, the seat, `"bot"` for the bots' commands or the `source` given to
        `issue`, the command in the shape `issue` takes (so a replay can issue it
        again), and `None` or the reject. A command that raised is not in it.
        """
    def catalog(self) -> dict[str, Any]:
        """The match's fixed data, under the names commands use.

        Keys: `balance_version`, `map_version`, `ticks_per_sec`, `map_size`; `seats`
        (`seat`, `team`, `role`, `champion`); `landmarks` (`name`, `pos`);
        `landmark_aliases` (each alias to the landmark name it stands for); `camps`
        (`name`, `kind`, `side`, `pos`); `objectives` (`name`, `pos`); `fountains`
        (`team`, `pos`); `champions` (`name`, `role`, `ranged`, `base` and `growth`
        stats, `level_order` as 18 slots, `abilities` with `slot`, `name`, `targeting`,
        `range`, `cooldown` and `mana` by rank, and `text`, and the `summoner` spell
        beside Flash); `summoners` (`name`, `text`, `cooldown`) for flash, smite, and
        heal; and `items` (`id`, `name`, `cost`, `max_stack`, `mods`).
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
