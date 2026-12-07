"""The decision format: what a model answers each turn, and how the answer becomes commands.

`ACTION_FORMAT` tells the model the format; `parse_decision` reads its reply into a
`Decision` whose commands are in the strict form `Engine.issue` takes. The command
tables below are the single source for both.
"""

import json
import math
import re
import struct
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

from moba_env.catalog import Catalog, normalize_name

MAX_ACTIONS = 8
MAX_CHAT_CHARS = 200
MAX_NOTES_CHARS = 2000


@dataclass(frozen=True)
class Decision:
    """A model's reply, read.

    `valid` is `False` only when there is no reply, no JSON object in it, it is cut off
    inside one, or the last object is not a decision; `failure` then says which and
    nothing else is set, so the previous standing order stays.
    A valid decision carries only commands in the strict form `Engine.issue` takes,
    none of which makes it raise: each order or action that could not be read is
    dropped, with a line in `errors` for the model's next turn. `standing_order` is
    `None` when the decision keeps the current one; `chat` and `notes` are already cut
    to their limits, `chat_truncated` saying whether the chat was.
    """

    valid: bool
    failure: str | None
    standing_order: dict[str, Any] | None
    actions: list[dict[str, Any]]
    chat: str | None
    chat_truncated: bool
    notes: str | None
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
    """`value` as a message shows it: as JSON, a string cut to `limit` characters, or by
    its kind."""
    if isinstance(value, list):
        return "an array"
    if isinstance(value, dict):
        return "an object"
    if isinstance(value, str) and len(value) > limit:
        return json.dumps(value[:limit], ensure_ascii=False) + "..."
    return json.dumps(value, ensure_ascii=False)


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


# Whole decisions, shown in `ACTION_FORMAT` as written here. Together they use every
# command type and every convenience; they are written for Blue top, so each element
# reads for that seat.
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
        "actions": [{"type": "place_ward", "point": "top river"}],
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
            {"type": "place_ward", "point": "bot river", "kind": "sentry"},
        ]
    },
]

ACTION_FORMAT = "\n".join(
    [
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
        "Examples:",
        *(json.dumps(example) for example in EXAMPLE_DECISIONS),
    ]
)

# Where a JSON object can start: `{`, any JSON whitespace, then `"`, `}`, or the end of
# the text. The decoder refuses any other `{` at once, but its error counts lines from
# the start of the text, so trying every `{` in a long reply of braces would take
# quadratic time.
_OBJECT_START = re.compile(r'\{[ \t\n\r]*(?:["}]|\Z)')

# What the decoder stops at when the text ends partway through a value, from where its
# error points to the end: whitespace (a key, value, or delimiter was still to come), a
# literal or `-` cut short where a value was expected, a number's point or exponent
# before its digits, or a `\u` escape before its four hex digits. ("Unterminated string"
# needs no pattern: the string ran to the end.)
_CUT_SPACE = re.compile(r"[ \t\n\r]*")
_CUT_VALUE = re.compile(r"-?(I(n(f(i(n(i(t)?)?)?)?)?)?)?|t(r(u)?)?|f(a(l(s)?)?)?|n(u(l)?)?|N(a)?")
_CUT_NUMBER = re.compile(r"\.|[eE][-+]?")
_CUT_ESCAPE = re.compile(r"u[0-9a-fA-F]{0,3}")


def _ended(text: str, error: json.JSONDecodeError) -> bool:
    """Whether decoding failed only because `text` ended: more text could have fixed it."""
    pos, msg = error.pos, error.msg
    if _CUT_SPACE.fullmatch(text, pos) or msg.startswith("Unterminated string"):
        return True
    if msg == "Expecting value":
        return _CUT_VALUE.fullmatch(text, pos) is not None
    if msg == "Expecting ',' delimiter":
        return text[pos - 1].isdigit() and _CUT_NUMBER.fullmatch(text, pos) is not None
    if msg.startswith("Invalid \\uXXXX escape"):
        return _CUT_ESCAPE.fullmatch(text, pos) is not None
    return False


def _scan(text: str) -> tuple[dict[str, Any] | None, bool]:
    """The last JSON object in `text` outside any other, and whether the text is cut off
    inside an object: it ends inside an object still open, and the last complete object,
    if there is one, is inside that one."""
    decoder = json.JSONDecoder()
    found, found_at, cut_at = None, -1, -1
    i = 0
    while (start := _OBJECT_START.search(text, i)) is not None:
        at = start.start()
        try:
            found, i = decoder.raw_decode(text, at)
            found_at = at
            continue
        except json.JSONDecodeError as error:
            if cut_at < 0 and _ended(text, error):
                # Open to the end, so every later object is inside it.
                cut_at = at
        except (ValueError, RecursionError):
            # Ints beyond Python's digit limit; nesting deeper than the stack.
            pass
        i = at + 1
    return found, cut_at >= 0 and (found is None or found_at > cut_at)


def extract_last_json_object(text: str) -> dict[str, Any] | None:
    """The last JSON object in `text` outside any other, or `None` if there is none.

    The scan runs from the start: at each `{` it decodes a JSON value there; an object
    is recorded and the scan resumes after its end, anything unreadable moves the scan
    one character on. So an example a model writes in its reasoning loses to its final
    answer, an object nested in a complete one is never taken for the top level, and
    braces inside strings stay in their strings.

    Two consequences of the scan: an array holding objects yields its last object (a
    model that wraps its answer in a list meant the object), while an array of anything
    else yields nothing; and a cut-off object yields the last complete object inside it,
    if any, which `parse_decision` refuses as a cut-off reply.
    """
    return _scan(text)[0]


# The decision's keys, by their names in any case and spacing.
_DECISION_KEYS = {
    normalize_name(key): key for key in ("standing_order", "actions", "chat", "notes")
}


def parse_decision(text: str | None, seat: int, catalog: Catalog) -> Decision:
    """`seat`'s reply `text` (`None` for no reply) read as `ACTION_FORMAT` describes.

    The decision is the last JSON object in the text (`extract_last_json_object`). Names
    are read in any case and spacing (`catalog.normalize_name`): the decision keys
    `standing_order`, `actions`, `chat`, and `notes`; landmarks, camps, items, and roles
    through `catalog`; and command types, lanes, objectives, and ward and ping kinds to
    their exact wire values. Other keys beside a decision key are ignored, and a key
    (there or inside a command) whose value is `null` counts as absent.

    An object other than `{}` with no decision key is invalid: it is usually the inner
    object the scan found inside a broken outer one (a trailing comma, a comment, or
    single quotes), and the failure names its keys.

    A reply cut off inside a JSON object is invalid, so the model learns it was cut: it
    ends inside an object still open, and the last complete object, if there is one, is
    inside that one. So an object left open after a complete answer (a stray `{"` at the
    end) does not replace the answer, and a `{` that fails before the end (prose such
    as "use { for objects") is no cut at all.
    """
    if text is None:
        return _invalid("no response")
    found, cut = _scan(text)
    if cut:
        return _invalid("reply cut off inside a JSON object")
    if found is None:
        return _invalid("no JSON object found")
    decision: dict[str, Any] = {}
    for key, value in found.items():
        if (name := _DECISION_KEYS.get(normalize_name(key))) is not None:
            decision[name] = value
    if found and not decision:
        keys = [_shown(key, limit=20) for key in list(found)[:3]] + ["..."] * (len(found) > 3)
        return _invalid(
            f"the last JSON object is not a decision (it has {', '.join(keys)});"
            " check for trailing commas or comments"
        )
    ctx = _Context(seat, catalog)
    errors: list[str] = []
    standing_order = None
    if decision.get("standing_order") is not None:
        standing_order = _read(ctx, decision["standing_order"], "standing_order", _ORDERS, errors)
    actions = []
    given = decision.get("actions")
    if given is not None and not isinstance(given, list):
        errors.append(f"actions: must be an array, got {_shown(given)}")
    elif given is not None:
        for i, value in enumerate(given):
            where = f"actions[{i}]"
            if i >= MAX_ACTIONS:
                errors.append(f"{where}: dropped, at most {MAX_ACTIONS} actions are taken")
            elif (command := _read(ctx, value, where, _ACTIONS, errors)) is not None:
                actions.append(command)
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
        errors=errors,
    )


def _invalid(failure: str) -> Decision:
    return Decision(False, failure, None, [], None, False, None, [])


def _text(decision: dict[str, Any], key: str, errors: list[str]) -> str | None:
    value = decision.get(key)
    if value is None or isinstance(value, str):
        return value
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
    return command
