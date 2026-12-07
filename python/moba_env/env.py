"""`MobaEnv`: the multi-agent environment over `Engine`, in the PettingZoo parallel shape."""

from collections.abc import Iterable, Mapping, Sequence
from typing import Any

from moba_env._core import Engine

Observations = dict[int, dict[str, Any]]
Infos = dict[int, dict[str, Any]]
StepResult = tuple[Observations, dict[int, float], dict[int, bool], dict[int, bool], Infos]


class MobaEnv:
    """A match whose agent seats are driven by the caller and the rest by scripted bots.

    Every dict `reset` and `step` return is keyed by agent seat. The reward is sparse:
    0 until the step in which the game ends, then +1 for the winning team's agents, -1
    for the losing team's, and 0 for every agent on a draw. The time cap is a rule with
    a tiebreak, so `truncations` are always `False`.

    `MobaEnv` never drains the engine's command log; whoever records the match owns it.
    """

    def __init__(
        self,
        *,
        max_game_secs: int = 2400,
        bot_seats: Iterable[int] = (),
        bot_decide_every_ticks: int = 10,
    ) -> None:
        self._max_game_secs = max_game_secs
        self._bot_seats = frozenset(bot_seats)
        self._bot_decide_every_ticks = bot_decide_every_ticks
        self._engine: Engine | None = None
        self._event_count = 0
        # Validate the arguments now rather than at the first `reset`.
        Engine(
            0,
            max_game_secs=max_game_secs,
            bot_seats=self._bot_seats,
            bot_decide_every_ticks=bot_decide_every_ticks,
        )
        self.agents: list[int] = [s for s in range(10) if s not in self._bot_seats]

    @property
    def engine(self) -> Engine:
        """The current match's engine; `RuntimeError` before `reset`."""
        if self._engine is None:
            raise RuntimeError("reset() must be called before using the engine")
        return self._engine

    def reset(self, seed: int) -> Observations:
        """Starts a new match, dropping any current one, and observes every agent seat."""
        self._engine = Engine(
            seed,
            max_game_secs=self._max_game_secs,
            bot_seats=self._bot_seats,
            bot_decide_every_ticks=self._bot_decide_every_ticks,
        )
        self._event_count = 0
        return {seat: self._engine.observe(seat) for seat in self.agents}

    def step(self, commands: Mapping[int, Sequence[dict[str, Any]]], ticks: int = 1) -> StepResult:
        """Issues `commands`, plays up to `ticks` ticks, and returns the five PettingZoo dicts.

        Every key of `commands` must be an agent seat, else `ValueError` and nothing is
        issued; an agent seat left out issues nothing. Seats are served in ascending
        order, each seat's commands in sequence order. A malformed command raises from
        `Engine.issue` when it is reached, leaving the commands before it issued.

        `infos[seat]` holds `rejects` (`(index, reason)` for each of the seat's commands
        refused, `index` its position in the seat's sequence), `team` and `enemy` (the
        `team_stats` entries of the seat's team and the other), and `events` (the engine
        events of this step). Observations carry the announcements and pings of this step.

        `ticks` below 1 raises `ValueError`; a game already over raises `RuntimeError`.
        """
        engine = self.engine
        if engine.outcome is not None:
            raise RuntimeError("the game is over; call reset()")
        if ticks < 1:
            raise ValueError(f"ticks must be at least 1, got {ticks}")
        for seat in commands:
            if seat not in self.agents:
                raise ValueError(f"seat {seat} is not an agent seat")

        start_tick = engine.tick
        rejects: dict[int, list[tuple[int, str]]] = {seat: [] for seat in self.agents}
        for seat in sorted(commands):
            for index, command in enumerate(commands[seat]):
                reason = engine.issue(seat, command)
                if reason is not None:
                    rejects[seat].append((index, reason))
        engine.advance(ticks)

        events = engine.events(self._event_count)
        self._event_count += len(events)
        outcome = engine.outcome
        teams = engine.team_stats()
        winner = None if outcome is None else outcome["winner"]

        observations: Observations = {}
        rewards: dict[int, float] = {}
        infos: Infos = {}
        for seat in self.agents:
            observation = engine.observe(seat, since=start_tick)
            observations[seat] = observation
            mine = 0 if observation["team"] == "blue" else 1
            rewards[seat] = (
                0.0 if winner is None else 1.0 if observation["team"] == winner else -1.0
            )
            infos[seat] = {
                "rejects": rejects[seat],
                "team": teams[mine],
                "enemy": teams[1 - mine],
                "events": events,
            }
        done = outcome is not None
        return (
            observations,
            rewards,
            {seat: done for seat in self.agents},
            {seat: False for seat in self.agents},
            infos,
        )
