"""`Catalog`: the match's fixed data with lookups by the names models write."""

import re
from typing import Any

_SEPARATORS = re.compile(r"[\s_-]+")


def normalize_name(name: str) -> str:
    """`name` as every lookup compares it: lowercase, each run of spaces, `_`, and `-`
    one space, and no space at either end."""
    return _SEPARATORS.sub(" ", name).strip().lower()


class Catalog:
    """`Engine.catalog()` (kept as `raw`) with lookups by name.

    Every name lookup is case-insensitive, counts each run of spaces, `_`, and `-` as
    one space, and ignores space at either end, so `"Blue  Haste-Camp"` finds
    `"blue haste camp"`.
    """

    def __init__(self, raw: dict[str, Any]) -> None:
        self.raw = raw
        self._positions = {lm["name"]: (lm["pos"][0], lm["pos"][1]) for lm in raw["landmarks"]}
        self._landmarks = {normalize_name(name): name for name in self._positions}
        for alias, name in raw["landmark_aliases"].items():
            self._landmarks[normalize_name(alias)] = name
        self._camps = {camp["name"] for camp in raw["camps"]}
        self._items: dict[str, str] = {}
        for item in raw["items"]:
            self._items[normalize_name(item["id"])] = item["id"]
            self._items[normalize_name(item["name"])] = item["id"]
        self._seats: dict[int, dict[str, Any]] = {seat["seat"]: seat for seat in raw["seats"]}
        self._roles: dict[tuple[str, str], int] = {
            (normalize_name(seat["team"]), normalize_name(seat["role"])): seat["seat"]
            for seat in raw["seats"]
        }
        self._champions: dict[str, dict[str, Any]] = {
            normalize_name(c["name"]): c for c in raw["champions"]
        }

    def _landmark_name(self, name: str) -> str | None:
        return self._landmarks.get(normalize_name(name))

    def landmark(self, name: str) -> tuple[float, float] | None:
        """The position of the landmark `name` (or an alias of one), `None` if unknown."""
        found = self._landmark_name(name)
        return None if found is None else self._positions[found]

    def item(self, name: str) -> str | None:
        """The id of the item `name` (its id or its display name), `None` if unknown."""
        return self._items.get(normalize_name(name))

    def camp(self, name: str) -> str | None:
        """The landmark name of the camp `name`, `None` if it names no camp."""
        found = self._landmark_name(name)
        return found if found in self._camps else None

    def seat(self, seat: int) -> dict[str, Any]:
        """`seat`'s `seat`, `team`, `role`, and `champion`; `KeyError` if no such seat."""
        return self._seats[seat]

    def seat_of(self, team: str, role: str) -> int:
        """The seat that plays `role` for `team`; `KeyError` if there is none."""
        return self._roles[(normalize_name(team), normalize_name(role))]

    def champion(self, name: str) -> dict[str, Any]:
        """The champion `name`; `KeyError` if unknown."""
        return self._champions[normalize_name(name)]
