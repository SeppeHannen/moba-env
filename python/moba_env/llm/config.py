"""The match config: a TOML file with the seed, the caps, and who plays each seat.

    seed = 7
    decision_interval = 4.0     # game seconds, a whole number of ticks
    max_game_secs = 2400

    [teams.blue]                # seat keys for the team's five seats
    kind = "llm"
    base_url = "https://openrouter.ai/api/v1"
    model = "qwen/qwen3-235b-a22b-2507"
    api_key_env = "OPENROUTER_API_KEY"
    max_tokens = 4000
    chat = true                 # team chat on for this team (the default)

    [teams.blue.roles.support]  # seat keys for one role's seat, over the team's
    kind = "bot"

    [teams.red]
    kind = "bot"

The other top-level keys are `history_decisions`, `auto_level`, and
`bot_decide_every_ticks`; the seat keys are `SeatConfig`'s fields.
"""

import math
import tomllib
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Literal

from moba_env._core import TICKS_PER_SEC
from moba_env.llm.adapter import check_base_url, check_extra
from moba_env.llm.errors import ConfigError

__all__ = [
    "ROLES",
    "TEAMS",
    "MatchConfig",
    "SeatConfig",
    "decision_ticks",
    "load_config",
    "parse_config",
]

TEAMS = ("blue", "red")
# Each team's roles in seat order: seat n is TEAMS[n // 5] and ROLES[n % 5].
ROLES = ("top", "jungle", "mid", "bot", "support")


@dataclass
class SeatConfig:
    """Who plays a seat: a model behind an OpenAI-compatible endpoint (`llm`), the
    engine's scripted bot (`bot`), or a fixed reply (`stub`, `response`).

    `label` names the player in results. The keys from `base_url` to
    `cached_input_price_per_mtok` are an `llm` seat's: they go to
    `OpenAICompatibleAdapter`, and the prices (USD per million prompt, completion, and
    cached prompt tokens) give the seat's cost.
    """

    kind: Literal["llm", "bot", "stub"]
    label: str
    base_url: str | None = None
    model: str | None = None
    api_key_env: str | None = None
    temperature: float | None = None
    max_tokens: int | None = None
    timeout_s: float = 120.0
    retries: int = 4
    extra: dict[str, Any] = field(default_factory=dict)
    input_price_per_mtok: float | None = None
    output_price_per_mtok: float | None = None
    cached_input_price_per_mtok: float | None = None
    response: str | None = None


@dataclass(kw_only=True)
class MatchConfig:
    """A match: its seed and caps, how often the seats decide, how many past decisions
    each seat is shown, whether skill points left unspent are spent for it, how often
    bots decide, which teams have chat, the ten seats in seat order, and the TOML it was
    read from."""

    seed: int
    decision_interval: float = 4.0
    max_game_secs: int = 2400
    history_decisions: int = 3
    auto_level: bool = True
    bot_decide_every_ticks: int = 10
    chat: dict[str, bool] = field(default_factory=lambda: dict.fromkeys(TEAMS, True))
    seats: list[SeatConfig]
    source_text: str = ""


def decision_ticks(decision_interval: float) -> int:
    """`decision_interval` game seconds in ticks; `ConfigError` unless that is a whole
    number of at least one."""
    ticks = decision_interval * TICKS_PER_SEC
    if not (math.isfinite(ticks) and round(ticks) >= 1 and math.isclose(ticks, round(ticks))):
        raise ConfigError(
            f"decision_interval: must be a whole number of ticks ({TICKS_PER_SEC} per second),"
            f" at least one, got {decision_interval!r}"
        )
    return round(ticks)


def load_config(path: Path) -> MatchConfig:
    """The config in the file at `path` (`parse_config`)."""
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as e:
        raise ConfigError(f"cannot read {path}: {e.strerror or e}") from None
    except UnicodeError as e:
        raise ConfigError(f"cannot read {path}: {e}") from None
    return parse_config(text)


def parse_config(text: str) -> MatchConfig:
    """The config `text` describes, or `ConfigError` naming the key path of the first
    problem: an unknown or missing key, or a value of the wrong type or out of range.

    A team's seat keys apply to its five seats and a role's to its own, over the team's.
    A table may set only keys its own kind uses (its team's kind, for a role that sets
    none); a seat drops the keys it inherits that its kind does not use. Its label
    defaults to the model, or `"bot"`, or `"stub"`. A role that gives its seat another
    kind, model, or base URL than the team's does not take the team's label, which names
    what the team's seats play, unless it sets its own.
    """
    try:
        raw = tomllib.loads(text)
    except tomllib.TOMLDecodeError as e:
        raise ConfigError(f"not valid TOML: {e}") from None
    values = _read(raw, {**_MATCH_KEYS, "teams": _table}, "")
    _needed(values, "seed", "")
    teams = _read(_needed(values, "teams", ""), dict.fromkeys(TEAMS, _table), "teams")
    del values["teams"]
    chat: dict[str, bool] = {}
    seats: list[SeatConfig] = []
    for team in TEAMS:
        path = f"teams.{team}"
        table = _read(_needed(teams, team, "teams"), {**_SEAT_KEYS, **_TEAM_KEYS}, path)
        chat[team] = table.pop("chat", True)
        roles = _read(table.pop("roles", {}), dict.fromkeys(ROLES, _table), f"{path}.roles")
        if "kind" in table:
            _used(table, table["kind"], path)
        for role in ROLES:
            role_path = f"{path}.roles.{role}"
            seats.append(
                _seat(table, _read(roles.get(role, {}), _SEAT_KEYS, role_path), path, role_path)
            )
    config = MatchConfig(**values, chat=chat, seats=seats, source_text=text)
    decision_ticks(config.decision_interval)
    return config


# How a key's value is checked: given the key path and the value, the value as kept,
# or `ConfigError`.
_Check = Callable[[str, Any], Any]


def _text(path: str, value: Any) -> str:
    if isinstance(value, str):
        return value
    raise ConfigError(f"{path}: must be a string, got {value!r}")


def _flag(path: str, value: Any) -> bool:
    if isinstance(value, bool):
        return value
    raise ConfigError(f"{path}: must be true or false, got {value!r}")


def _table(path: str, value: Any) -> dict[str, Any]:
    if isinstance(value, dict):
        return value
    raise ConfigError(f"{path}: must be a table, got {value!r}")


def _url(path: str, value: Any) -> str:
    check_base_url(_text(path, value), path)
    return str(value)


def _extra(path: str, value: Any) -> dict[str, Any]:
    check_extra(_table(path, value), path)
    return dict(value)


def _kind(path: str, value: Any) -> str:
    if value in _USES:
        return str(value)
    raise ConfigError(f'{path}: must be "llm", "bot", or "stub", got {value!r}')


def _integer(low: int, high: int | None = None) -> _Check:
    def check(path: str, value: Any) -> int:
        if (
            isinstance(value, int)
            and not isinstance(value, bool)
            and low <= value
            and (high is None or value <= high)
        ):
            return value
        bound = f"of at least {low}" if high is None else f"from {low} to {high}"
        raise ConfigError(f"{path}: must be an integer {bound}, got {value!r}")

    return check


def _number(low: float, *, above: bool = False) -> _Check:
    """A finite number of at least `low`, or above it."""

    def check(path: str, value: Any) -> float:
        x = None
        if isinstance(value, int | float) and not isinstance(value, bool):
            try:
                x = float(value)
            except OverflowError:
                pass
        if x is not None and math.isfinite(x) and (x > low if above else x >= low):
            return x
        bound = "above" if above else "of at least"
        raise ConfigError(f"{path}: must be a number {bound} {low:g}, got {value!r}")

    return check


_MATCH_KEYS: dict[str, _Check] = {
    "seed": _integer(0, 2**64 - 1),
    "decision_interval": _number(0, above=True),
    "max_game_secs": _integer(1, 2**32 - 1),
    "history_decisions": _integer(0),
    "auto_level": _flag,
    "bot_decide_every_ticks": _integer(1, 2**32 - 1),
}
_SEAT_KEYS: dict[str, _Check] = {
    "kind": _kind,
    "label": _text,
    "base_url": _url,
    "model": _text,
    "api_key_env": _text,
    "temperature": _number(0),
    "max_tokens": _integer(1),
    "timeout_s": _number(0, above=True),
    "retries": _integer(0),
    "extra": _extra,
    "input_price_per_mtok": _number(0),
    "output_price_per_mtok": _number(0),
    "cached_input_price_per_mtok": _number(0),
    "response": _text,
}
_TEAM_KEYS: dict[str, _Check] = {"chat": _flag, "roles": _table}
# The seat keys each kind uses, and those it needs.
_USES: dict[str, frozenset[str]] = {
    "llm": frozenset(_SEAT_KEYS) - {"response"},
    "bot": frozenset({"kind", "label"}),
    "stub": frozenset({"kind", "label", "response"}),
}
# The keys that say what plays a seat: a role that changes one takes no label from its team.
_PLAYER = ("kind", "model", "base_url")
_NEEDS: dict[str, tuple[str, ...]] = {
    "llm": ("base_url", "model"),
    "bot": (),
    "stub": ("response",),
}


def _read(table: dict[str, Any], keys: dict[str, _Check], path: str) -> dict[str, Any]:
    """`table`'s values, each checked; `ConfigError` for a key not in `keys`."""
    values = {}
    for key, value in table.items():
        where = f"{path}.{key}" if path else key
        if key not in keys:
            raise ConfigError(f"{where}: unknown key")
        values[key] = keys[key](where, value)
    return values


def _needed(table: dict[str, Any], key: str, path: str) -> Any:
    if key not in table:
        raise ConfigError(f"{path + '.' if path else ''}{key}: missing")
    return table[key]


def _used(table: dict[str, Any], kind: str, path: str) -> None:
    """`ConfigError` for a key `table` sets that seats of `kind` do not use."""
    for key in table:
        if key not in _USES[kind]:
            raise ConfigError(f"{path}.{key}: {kind} seats do not use it")


def _seat(team: dict[str, Any], role: dict[str, Any], team_path: str, role_path: str) -> SeatConfig:
    """The seat a team's keys and its role's make."""
    merged = {**team, **role}
    if "label" not in role and any(role.get(k, team.get(k)) != team.get(k) for k in _PLAYER):
        merged.pop("label", None)
    kind = _needed(merged, "kind", team_path)
    _used(role, kind, role_path)
    path = role_path if "kind" in role else team_path
    for key in _NEEDS[kind]:
        _needed(merged, key, path)
    if kind == "llm" and ("input_price_per_mtok" in merged) != ("output_price_per_mtok" in merged):
        raise ConfigError(f"{path}: input_price_per_mtok and output_price_per_mtok go together")
    if (
        kind == "llm"
        and "cached_input_price_per_mtok" in merged
        and "input_price_per_mtok" not in merged
    ):
        raise ConfigError(f"{path}: cached_input_price_per_mtok needs input_price_per_mtok")
    values = {key: value for key, value in merged.items() if key in _USES[kind]}
    values.setdefault("label", merged["model"] if kind == "llm" else kind)
    return SeatConfig(**values)
