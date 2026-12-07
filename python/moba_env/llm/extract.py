"""Finding a model's answer in its reply: the last JSON object, and whether it was cut off."""

import json
import re
from typing import Any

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


def scan(text: str) -> tuple[dict[str, Any] | None, bool]:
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
    return scan(text)[0]
