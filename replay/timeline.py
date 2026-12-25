"""Commands, checkpoints and highlights from a verified match."""

from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path
from typing import assert_never

from moba_env import recording
from moba_env.replay import verify_replay

from .interface import ReplayEvent, Seat


@dataclass(frozen=True)
class Timeline:
    header: recording.Header
    outcome: recording.Outcome
    commands: list[list[recording.Entry]]
    checkpoints: dict[int, int]
    events: list[recording.Event]


def read_timeline(path: Path) -> Timeline:
    """Require a complete match that reproduces under the installed engine."""
    report = verify_replay(path)
    if not report.ok:
        raise ValueError("Replay verification failed: " + "; ".join(report.mismatches))

    rows = recording.records(path)
    header = next(rows)
    # verify_replay already checked the installed rules, balance and map.
    if not isinstance(header, recording.Header):
        raise ValueError("Expected a replay header")
    batches: list[recording.Commands] = []
    checkpoints: dict[int, int] = {}
    events: list[recording.Event] = []
    for row in rows:
        match row:
            case recording.Snapshot():
                checkpoints[row.tick] = row.hash
            case recording.Commands():
                batches.append(row)
            case recording.Event():
                events.append(row)
            case recording.End():
                commands: list[list[recording.Entry]] = [[] for _ in range(row.outcome.tick)]
                for batch in batches:
                    commands[batch.tick].extend(batch.entries)
                return Timeline(header, row.outcome, commands, checkpoints, events)
            case recording.Aborted():
                raise ValueError(
                    f"Expected a completed match, aborted at tick {row.tick}: {row.reason}"
                )
            case recording.Header():
                raise ValueError("Expected a single header at the start of the replay")
            case _:
                assert_never(row)
    raise ValueError("Expected the replay to end with an outcome")


def highlights(events: list[recording.Event], seats: dict[int, Seat]) -> Iterator[ReplayEvent]:
    """Label events with the first tick whose state includes their effects."""
    for record in events:
        tick = record.tick + 1
        event = record.event
        match event:
            case recording.ChampionKilled():
                victim = seats[event.victim]
                if event.killer is None:
                    yield ReplayEvent(
                        tick, "kill", f"Environment defeated {victim.name}", None, victim.number
                    )
                else:
                    killer = seats[event.killer]
                    yield ReplayEvent(
                        tick,
                        "kill",
                        f"{killer.name} defeated {victim.name}",
                        killer.side,
                        killer.number,
                    )
            case recording.ObjectiveSpawned():
                yield ReplayEvent(
                    tick, "objective", f"{event.objective.title()} spawned", None, None
                )
            case recording.ObjectiveKilled():
                label = f"{event.team.title()} took {event.objective.title()}"
                yield ReplayEvent(tick, "objective", label, event.team, event.by)
            case recording.StructureDestroyed():
                structure = event.kind
                parts = (event.team, structure.lane, structure.tier, structure.type)
                name = " ".join(part for part in parts if part).replace("_", " ").capitalize()
                yield ReplayEvent(
                    tick,
                    "structure",
                    f"{name} destroyed",
                    "blue" if event.team == "red" else "red",
                    event.by,
                )
            case recording.BarracksRespawned() | recording.GameOver():
                # Respawns and match outcome are displayed from the frame and match state.
                continue
            case _:
                assert_never(event)
