"""The decision format: what a model answers each turn, and how the answer becomes commands."""

import json
import re
from typing import Any

# Where a JSON object can start: `{`, any JSON whitespace, then `"` or `}`. The decoder
# refuses any other `{` at once, but its error counts lines from the start of the text,
# so trying every `{` in a long reply of braces would take quadratic time.
_OBJECT_START = re.compile(r'\{[ \t\n\r]*["}]')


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
    if any.
    """
    decoder = json.JSONDecoder()
    found = None
    i = 0
    while (start := _OBJECT_START.search(text, i)) is not None:
        try:
            found, i = decoder.raw_decode(text, start.start())
        except (ValueError, RecursionError):
            # ValueError covers JSONDecodeError and ints beyond Python's digit limit;
            # RecursionError, nesting deeper than the stack.
            i = start.start() + 1
    return found
