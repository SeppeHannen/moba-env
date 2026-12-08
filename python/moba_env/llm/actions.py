"""The decision format: what a model answers each turn, and how the answer becomes commands.

`action_format` tells a team's models the format; `parse_decision` reads a reply into a
`Decision` whose commands are in the strict form `Engine.issue` takes, each as the
command log will hold it (`canonical_command`). The command tables below are the
single source for both.
"""

import copy
import json
import math
import re
import struct
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

from moba_env._core import canonical_command
from moba_env.catalog import Catalog, normalize_name
from moba_env.llm.extract import extract_last_json_object, scan

__all__ = [
    "EXAMPLE_DECISIONS",
    "MAX_ACTIONS",
    "MAX_CHAT_CHARS",
    "MAX_NOTES_CHARS",
    "MAX_REPLY_CHARS",
    "Decision",
    "action_format",
    "example_decisions",
    "extract_last_json_object",
    "parse_decision",
]

MAX_ACTIONS = 8
MAX_CHAT_CHARS = 200
MAX_NOTES_CHARS = 2000
MAX_REPLY_CHARS = 32_000


@dataclass(frozen=True)
class Decision:
    """A model's reply, read.

    `valid` is `False` only when there is no reply, no JSON object in it, it is cut off
    inside one, or the last object is not a decision; `failure` then says which and
    nothing else is set, so the previous standing order stays.
    A valid decision carries only commands in the strict form `Engine.issue` takes,
    each as the command log will hold it (`canonical_command`: a point's coordinates
    the engine's 32-bit floats, `attack_unit`'s `cast` always present), none of which
    makes it raise: each order or action that could not be read is
    dropped, with a line in `errors` for the model's next turn. `standing_order` is
    `None` when the decision keeps the current one; `chat` and `notes` are already cut
    to their limits, `chat_truncated` and `notes_truncated` saying whether each was.
    """

    valid: bool
    failure: str | None
    standing_order: dict[str, Any] | None
    actions: list[dict[str, Any]]
    chat: str | None
    chat_truncated: bool
    notes: str | None
    notes_truncated: bool
    errors: list[str]


class _Invalid(Exception):
    """Why an order or action cannot be read: it is dropped and this is reported."""


@dataclass(frozen=True)
class _Context:
    """Who decides: the seat, and the catalog its names resolve through."""

    seat: int
    catalog: Catalog


# How a key's value resolves to its wire form: given the context, the key, and the
# value, the resolved value, or `_Invalid`.
_Resolve = Callable[[_Context, str, Any], Any]


def _shown(value: object, limit: int = 40) -> str:
    """`value` as a message shows it: by its kind for an array or object, else as JSON
    cut to `limit` characters and marked `...`. A string keeps its quotes and is cut
    only between characters, so no escape is split."""
    if isinstance(value, list):
        return "an array"
    if isinstance(value, dict):
        return "an object"
    shown = json.dumps(value, ensure_ascii=False)
    if len(shown) <= limit:
        return shown
    if not isinstance(value, str):
        return shown[:limit] + "..."
    kept, size = 0, len('""')
    for char in value:
        size += len(json.dumps(char, ensure_ascii=False)) - len('""')
        if size > limit:
            break
        kept += 1
    return json.dumps(value[:kept], ensure_ascii=False) + "..."


def _clean(text: str) -> str:
    """`text` with each unpaired surrogate (which JSON escapes can produce and UTF-8
    cannot encode) replaced by `?`."""
    return text.encode("utf-8", "replace").decode("utf-8")


def _one_of(names: tuple[str, ...]) -> str:
    """`"a" or "b"`, or `"a", "b", or "c"`."""
    quoted = [json.dumps(name) for name in names]
    if len(quoted) == 2:
        return " or ".join(quoted)
    return ", ".join(quoted[:-1]) + ", or " + quoted[-1]


def _coordinate(value: object) -> float | None:
    """`value` as the engine reads a coordinate: a number, not a boolean, that is finite
    as a 32-bit float; `None` if it is not one."""
    if isinstance(value, bool) or not isinstance(value, int | float):
        return None
    try:
        x = float(value)
        struct.pack("f", x)  # OverflowError beyond the 32-bit range
    except OverflowError:
        return None
    return x if math.isfinite(x) else None


def _point(ctx: _Context, key: str, value: Any) -> list[float]:
    if isinstance(value, str):
        pos = ctx.catalog.landmark(value)
        if pos is None:
            raise _Invalid(f"unknown landmark {_shown(value)}")
        return [pos[0], pos[1]]
    if isinstance(value, list) and len(value) == 2:
        x, y = (_coordinate(v) for v in value)
        if x is not None and y is not None:
            return [x, y]
    raise _Invalid(f"{key} must be [x, y] or a landmark name, got {_shown(value)}")


_UNIT = re.compile(r"#([0-9]{1,10})")
_MAX_UNIT = 2**32 - 1


def _unit(ctx: _Context, key: str, value: Any) -> int:
    unit = value
    if isinstance(value, str) and (match := _UNIT.fullmatch(value)):
        unit = int(match[1])
    if isinstance(unit, int) and not isinstance(unit, bool) and 0 <= unit <= _MAX_UNIT:
        return unit
    raise _Invalid(f'{key} must be a unit id such as 12 or "#12", got {_shown(value)}')


_ABILITIES = ("Q", "W", "E", "R")


def _ability(ctx: _Context, key: str, value: Any) -> str:
    if isinstance(value, str) and value.upper() in _ABILITIES:
        return value.upper()
    raise _Invalid(f"{key} must be {_one_of(_ABILITIES)}, got {_shown(value)}")


def _abilities(ctx: _Context, key: str, value: Any) -> list[str]:
    if not isinstance(value, list):
        raise _Invalid(f"{key} must be an array of abilities, got {_shown(value)}")
    return [_ability(ctx, f"{key}[{i}]", v) for i, v in enumerate(value)]


def _choice(names: tuple[str, ...]) -> _Resolve:
    """One of `names`, written in any case and spacing as names are."""
    wire = {normalize_name(name): name for name in names}

    def resolve(ctx: _Context, key: str, value: Any) -> str:
        name = wire.get(normalize_name(value)) if isinstance(value, str) else None
        if name is None:
            raise _Invalid(f"{key} must be {_one_of(names)}, got {_shown(value)}")
        return name

    return resolve


def _camp(ctx: _Context, key: str, value: Any) -> str:
    camp = ctx.catalog.camp(value) if isinstance(value, str) else None
    if camp is None:
        raise _Invalid(f"unknown camp {_shown(value)}")
    return camp


def _item(ctx: _Context, key: str, value: Any) -> str:
    item = ctx.catalog.item(value) if isinstance(value, str) else None
    if item is None:
        raise _Invalid(f"unknown item {_shown(value)}")
    return item


def _ally(ctx: _Context, key: str, value: Any) -> int:
    """An ally's seat, given as the seat or as a role on the deciding seat's team."""
    team = ctx.catalog.seat(ctx.seat)["team"]
    if isinstance(value, str):
        try:
            seat = ctx.catalog.seat_of(team, value)
        except KeyError:
            raise _Invalid(f"unknown role {_shown(value)}") from None
    elif isinstance(value, int) and not isinstance(value, bool):
        seat = value
    else:
        raise _Invalid(f"{key} must be an ally's seat or role, got {_shown(value)}")
    if seat == ctx.seat:
        raise _Invalid("cannot follow yourself")
    allies = {s["seat"] for s in ctx.catalog.raw["seats"] if s["team"] == team}
    if seat not in allies:
        raise _Invalid(f"{key} must be an ally's seat or role, got {_shown(value)}")
    return seat


@dataclass(frozen=True)
class _Key:
    """A key a command takes: how its value resolves, and what an absent one means."""

    resolve: _Resolve
    optional: bool = False
    # Put in an absent optional key's place; `None` leaves the key out.
    default: str | None = None


_LANES = ("top", "mid", "bot")
_OBJECTIVES = ("ember", "titan")
_WARD_KINDS = ("stealth", "sentry")
_PING_KINDS = ("danger", "on_my_way", "assist", "objective")

# Each command type and its keys besides "type", in `Engine.issue`'s schema.
_ORDERS: dict[str, dict[str, _Key]] = {
    "hold": {},
    "move_to": {"point": _Key(_point)},
    "attack_unit": {"target": _Key(_unit), "cast": _Key(_abilities, optional=True)},
    "attack_move": {"point": _Key(_point)},
    "farm": {"lane": _Key(_choice(_LANES))},
    "push": {"lane": _Key(_choice(_LANES))},
    "clear_camp": {"camp": _Key(_camp)},
    "take_objective": {"objective": _Key(_choice(_OBJECTIVES))},
    "follow": {"ally": _Key(_ally)},
    "retreat": {},
}
_ACTIONS: dict[str, dict[str, _Key]] = {
    "cast": {
        "ability": _Key(_ability),
        "unit": _Key(_unit, optional=True),
        "point": _Key(_point, optional=True),
    },
    "flash": {"point": _Key(_point)},
    "smite": {"target": _Key(_unit)},
    "heal": {},
    "recall": {},
    "buy": {"item": _Key(_item)},
    "sell": {"item": _Key(_item)},
    "use_potion": {},
    "level_up": {"ability": _Key(_ability)},
    "place_ward": {
        "point": _Key(_point),
        "kind": _Key(_choice(_WARD_KINDS), optional=True, default=_WARD_KINDS[0]),
    },
    "ping": {"point": _Key(_point), "kind": _Key(_choice(_PING_KINDS))},
}
# Every command type by its name in any case and spacing.
_TYPES = {normalize_name(kind): kind for kind in (*_ORDERS, *_ACTIONS)}


def _reference(commands: dict[str, dict[str, _Key]]) -> str:
    """`hold, move_to {point}, ...`: each type with its keys, `?` marking optional ones."""

    def entry(kind: str, keys: dict[str, _Key]) -> str:
        names = [key + "?" * spec.optional for key, spec in keys.items()]
        return f"{kind} {{{', '.join(names)}}}" if names else kind

    return ", ".join(entry(kind, keys) for kind, keys in commands.items())


# Whole decisions, shown to Blue's seats as written here and to Red's mirrored
# (`example_decisions`). Together they use every command type and every convenience;
# they are written for Blue top at the start, so each element reads for that seat.
EXAMPLE_DECISIONS: list[dict[str, Any]] = [
    {
        "standing_order": {"type": "farm", "lane": "top"},
        "actions": [{"type": "level_up", "ability": "q"}, {"type": "buy", "item": "Health Potion"}],
    },
    {
        "standing_order": {"type": "attack_unit", "target": "#12", "cast": ["Q", "E"]},
        "actions": [{"type": "smite", "target": 12}],
        "chat": "On their jungler, come help",
    },
    {
        "standing_order": {"type": "move_to", "point": "top river"},
        "actions": [{"type": "place_ward", "point": [900, 1000]}],
    },
    {
        "standing_order": {"type": "attack_move", "point": [6000, 6000]},
        "actions": [
            {"type": "cast", "ability": "W", "unit": "#7"},
            {"type": "cast", "ability": "E", "point": [6100, 5900]},
        ],
    },
    {
        "standing_order": {"type": "push", "lane": "mid"},
        "actions": [{"type": "cast", "ability": "R"}],
    },
    {"standing_order": {"type": "clear_camp", "camp": "blue haste camp"}},
    {
        "standing_order": {"type": "take_objective", "objective": "ember"},
        "actions": [{"type": "ping", "point": "ember pit", "kind": "objective"}],
    },
    {"standing_order": {"type": "follow", "ally": "jungle"}},
    {
        "standing_order": {"type": "retreat"},
        "actions": [
            {"type": "flash", "point": [1500, 1500]},
            {"type": "heal"},
            {"type": "use_potion"},
        ],
    },
    {
        "standing_order": {"type": "hold"},
        "actions": [{"type": "recall"}],
        "notes": "Enemy jungler seen top at 4:10.",
    },
    {
        "actions": [
            {"type": "sell", "item": "boots"},
            {"type": "buy", "item": "sentry_ward"},
            {"type": "place_ward", "point": [800, 1100], "kind": "sentry"},
        ]
    },
]

# The format's rules, before the examples.
_FORMAT_RULES = [
    (
        "Reply with a JSON object, after any reasoning: the last JSON object in your reply"
        " is your decision. Its keys are all optional:"
    ),
    (
        '"standing_order": one order, carried out every tick until replaced or done.'
        " Leave it out to keep your current order."
    ),
    f'"actions": a list of up to {MAX_ACTIONS} actions, done now in order.',
    f'"chat": one message to your team, up to {MAX_CHAT_CHARS} characters.',
    (
        '"notes": notes to yourself, shown to you every turn until you write new ones;'
        f" up to {MAX_NOTES_CHARS} characters."
    ),
    (
        'An order or action is an object with a "type" and the keys listed for it'
        " (? marks an optional key):"
    ),
    f"Orders: {_reference(_ORDERS)}.",
    f"Actions: {_reference(_ACTIONS)}.",
    (
        'point: [x, y] or a landmark name. target, unit: a unit id, as 12 or "#12".'
        f" ability: {_one_of(_ABILITIES)}."
    ),
    (
        "attack_unit cast: abilities to use on the target as they come up."
        " The cast action takes a unit or a point as its ability aims, or neither, never both."
    ),
    (
        f"lane: {_one_of(_LANES)}. camp: a camp name. objective: {_one_of(_OBJECTIVES)}."
        " ally: an ally's seat or role. item: an item's name or id."
    ),
    (
        f"place_ward kind: {_one_of(_WARD_KINDS)} (default {_WARD_KINDS[0]})."
        f" ping kind: {_one_of(_PING_KINDS)}."
    ),
    "An order or action that cannot be read is dropped and reported to you next turn.",
]


def example_decisions(team: str, catalog: Catalog) -> list[dict[str, Any]]:
    """`EXAMPLE_DECISIONS` as `team`'s seats read them: Blue's as written, Red's on its
    own side of the map, each point reflected by the map's mirror (`(size - y, size -
    x)`, the size from `catalog`) and each team word in a name swapped, so that every
    Red seat reads examples placed on its side as every Blue seat does."""
    if team == "blue":
        return copy.deepcopy(EXAMPLE_DECISIONS)
    size = catalog.raw["map_size"]
    return [_mirrored(example, size) for example in EXAMPLE_DECISIONS]


def _mirrored(value: Any, size: float, key: str | None = None) -> Any:
    """`value`, found under `key`, on Red's side: a point reflected, a camp or landmark
    name with its team word swapped, and whole numbers kept whole."""
    if isinstance(value, dict):
        return {k: _mirrored(v, size, k) for k, v in value.items()}
    if key == "point" and isinstance(value, list):
        x, y = value
        return [_whole(size - y), _whole(size - x)]
    if key in ("point", "camp") and isinstance(value, str):
        return _TEAM_WORD.sub(lambda m: _OTHER_TEAM[m[0]], value)
    if isinstance(value, list):
        return [_mirrored(v, size) for v in value]
    return value


_TEAM_WORD = re.compile(r"\b(?:blue|red)\b")
_OTHER_TEAM = {"blue": "red", "red": "blue"}


def _whole(x: float) -> float | int:
    return int(x) if float(x).is_integer() else x


def action_format(team: str, catalog: Catalog) -> str:
    """The decision format as `team`'s seats read it, its examples theirs
    (`example_decisions`)."""
    return "\n".join(
        [
            *_FORMAT_RULES,
            (
                "Examples, written for your team's top laner at the start;"
                " use points and names that fit you:"
            ),
            *(json.dumps(example) for example in example_decisions(team, catalog)),
        ]
    )


# The decision's keys, by their names in any case and spacing.
_DECISION_KEYS = {
    normalize_name(key): key for key in ("standing_order", "actions", "chat", "notes")
}


def parse_decision(text: str | None, seat: int, catalog: Catalog) -> Decision:
    """`seat`'s reply `text` (`None` for no reply) read as `action_format` describes.

    The decision is the last JSON object in the text (`extract_last_json_object`), so only
    the text's last `MAX_REPLY_CHARS` characters are read: the scan can take time
    quadratic in the length of what it reads, and a decision is far shorter. Names
    are read in any case and spacing (`catalog.normalize_name`): the decision keys
    `standing_order`, `actions`, `chat`, and `notes`; landmarks, camps, items, and roles
    through `catalog`; and command types, lanes, objectives, and ward and ping kinds to
    their exact wire values. Other keys beside a decision key are ignored, and a key
    (there or inside a command) whose value is `null` counts as absent; of keys that
    read as the same decision key, the first not `null` is taken.

    An object other than `{}` with no decision key is invalid: it is usually the inner
    object the scan found inside a broken outer one (a trailing comma, a comment, or
    single quotes), and the failure names its keys and the decision's.

    Every unpaired surrogate in `chat`, `notes`, the errors, and the failure is replaced
    by `?`, so each encodes as UTF-8.

    A reply cut off inside a JSON object is invalid, so the model learns it was cut: it
    ends inside an object still open, and the last complete object, if there is one, is
    inside that one. So an object left open after a complete answer (a stray `{"` at the
    end) does not replace the answer, and a `{` that fails before the end (prose such
    as "use { for objects") is no cut at all.
    """
    if text is None:
        return _invalid("no response")
    found, cut = scan(text[-MAX_REPLY_CHARS:])
    if cut:
        return _invalid("reply cut off inside a JSON object")
    if found is None:
        return _invalid("no JSON object found")
    decision: dict[str, Any] = {}
    has_key = False
    for key, value in found.items():
        if (name := _DECISION_KEYS.get(normalize_name(key))) is not None:
            has_key = True
            if value is not None:
                decision.setdefault(name, value)
    if found and not has_key:
        keys = [_shown(key, limit=20) for key in list(found)[:3]] + ["..."] * (len(found) > 3)
        expected = ", ".join(json.dumps(key) for key in _DECISION_KEYS.values())
        return _invalid(
            f"the last JSON object is not a decision (it has {', '.join(keys)};"
            f" a decision has {expected}); check for trailing commas or comments"
        )
    ctx = _Context(seat, catalog)
    errors: list[str] = []
    standing_order = None
    if "standing_order" in decision:
        standing_order = _read(ctx, decision["standing_order"], "standing_order", _ORDERS, errors)
    actions = []
    given = decision.get("actions")
    if given is not None and not isinstance(given, list):
        errors.append(f"actions: must be an array, got {_shown(given)}")
    elif given is not None:
        for i, value in enumerate(given[:MAX_ACTIONS]):
            if (command := _read(ctx, value, f"actions[{i}]", _ACTIONS, errors)) is not None:
                actions.append(command)
        if (dropped := len(given) - MAX_ACTIONS) > 0:
            where = f"{MAX_ACTIONS}..{len(given) - 1}" if dropped > 1 else f"{MAX_ACTIONS}"
            errors.append(
                f"actions[{where}]: dropped {dropped} action{'s' * (dropped > 1)},"
                f" at most {MAX_ACTIONS} are taken"
            )
    chat = _text(decision, "chat", errors)
    notes = _text(decision, "notes", errors)
    return Decision(
        valid=True,
        failure=None,
        standing_order=standing_order,
        actions=actions,
        chat=None if chat is None else chat[:MAX_CHAT_CHARS],
        chat_truncated=chat is not None and len(chat) > MAX_CHAT_CHARS,
        notes=None if notes is None else notes[:MAX_NOTES_CHARS],
        notes_truncated=notes is not None and len(notes) > MAX_NOTES_CHARS,
        errors=[_clean(error) for error in errors],
    )


def _invalid(failure: str) -> Decision:
    return Decision(False, _clean(failure), None, [], None, False, None, False, [])


def _text(decision: dict[str, Any], key: str, errors: list[str]) -> str | None:
    value = decision.get(key)
    if value is None:
        return None
    if isinstance(value, str):
        return _clean(value)
    errors.append(f"{key}: must be a string, got {_shown(value)}")
    return None


def _read(
    ctx: _Context,
    value: Any,
    where: str,
    commands: dict[str, dict[str, _Key]],
    errors: list[str],
) -> dict[str, Any] | None:
    """`value` as one of `commands` in wire form, or `None` with its error recorded."""
    try:
        return _command(ctx, value, commands)
    except _Invalid as invalid:
        errors.append(f"{where}: {invalid}")
        return None


def _command(ctx: _Context, value: Any, commands: dict[str, dict[str, _Key]]) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise _Invalid(f"must be an object, got {_shown(value)}")
    given_type = value.get("type")
    if given_type is None:
        raise _Invalid('missing key "type"')
    if not isinstance(given_type, str):
        raise _Invalid(f"type must be a string, got {_shown(given_type)}")
    kind = _TYPES.get(normalize_name(given_type))
    if kind is None:
        raise _Invalid(f"unknown command type {_shown(given_type)}")
    if kind not in commands:
        if kind in _ACTIONS:
            raise _Invalid(f"{kind} is an action, not a standing order")
        raise _Invalid(f"{kind} is a standing order, not an action")
    keys = commands[kind]
    for key in value:
        if key != "type" and key not in keys:
            takes = ", ".join(json.dumps(k) for k in keys) or 'only "type"'
            raise _Invalid(f"unknown key {_shown(key)} ({kind} takes {takes})")
    given = {key: v for key, v in value.items() if v is not None}
    if kind == "cast" and "unit" in given and "point" in given:
        raise _Invalid('cast takes "unit" or "point", not both')
    command: dict[str, Any] = {"type": kind}
    for key, spec in keys.items():
        if key in given:
            command[key] = spec.resolve(ctx, key, given[key])
        elif spec.default is not None:
            command[key] = spec.default
        elif not spec.optional:
            raise _Invalid(f"{kind} needs {_shown(key)}")
    try:
        # In the engine's own form, as the command log will hold it.
        return canonical_command(command)
    except (TypeError, ValueError) as e:
        raise _Invalid(str(e)) from None
