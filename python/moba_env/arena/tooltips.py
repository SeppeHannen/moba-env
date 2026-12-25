"""Compose concise spell text and upgrade comparisons from a single seat snapshot."""

from dataclasses import dataclass
from textwrap import wrap
from typing import NamedTuple

from .view import Ability, SpellAmount

AMOUNTS = {
    "magic": "Magic damage",
    "physical": "Physical damage",
    "bonus_physical": "Bonus physical damage",
    "true_damage": "True damage",
    "healing": "Healing",
    "shield": "Shield",
}
STAT_NAMES = {
    "ability_power": "AP",
    "attack_damage": "AD",
    "max_health": "max HP",
    "levels_gained": "levels gained",
}
BONUSES = {
    "armor": "Armor",
    "minion_heal": "Minion heal",
    "champion_or_monster_heal": "Hero/monster",
}


class RankChange(NamedTuple):
    label: str
    current: str
    upgraded: str


@dataclass(frozen=True)
class SpellTooltip:
    heading: str
    amount: SpellAmount | None
    lines: tuple[str, ...]
    changes: tuple[RankChange, ...] = ()


def spell_formula(amount: SpellAmount) -> tuple[str, ...]:
    """Format the engine's raw result and keep conditional damage separate."""
    stat = STAT_NAMES[amount.stat]
    label = AMOUNTS[amount.kind]
    lines = [
        f"{label}    {amount.base:g} + {amount.ratio:g} × {amount.stat_value:g} {stat} = {amount.total:g}"
    ]
    if amount.pulses > 1:
        lines.append(f"{amount.pulses} pulses   ·   {amount.per_pulse:g} per pulse")
    if amount.missing_health_ratio:
        lines.append(f"Plus {amount.missing_health_ratio:g} × target's missing HP on contact")
    return tuple(lines)


def rank_changes(ability: Ability) -> tuple[RankChange, ...]:
    """Compare only values changed by one point, holding equipment and level fixed."""
    after = ability.next_rank
    if after is None:
        return ()
    changes = [RankChange(f"Lv {ability.required_level}", "Now", f"Rank {ability.rank + 1}")]
    before = ability.amount
    if before and after.amount:
        if before.total != after.amount.total:
            label = AMOUNTS[before.kind] if before.kind in ("healing", "shield") else "Damage"
            changes.append(RankChange(label, f"{before.total:g}", f"{after.amount.total:g}"))
        if before.missing_health_ratio != after.amount.missing_health_ratio:
            changes.append(
                RankChange(
                    "Missing HP",
                    f"{before.missing_health_ratio:.0%}",
                    f"{after.amount.missing_health_ratio:.0%}",
                )
            )
    for name, value in ability.bonuses.items():
        if value != after.bonuses[name]:
            changes.append(RankChange(BONUSES[name], f"{value:g}", f"{after.bonuses[name]:g}"))
    if ability.duration != after.duration:
        changes.append(RankChange("Cooldown", f"{ability.duration:g}s", f"{after.duration:g}s"))
    if ability.mana != after.mana:
        changes.append(RankChange("Mana", f"{ability.mana:g}", f"{after.mana:g}"))
    return tuple(changes)


def ability_tooltip(ability: Ability, extended: bool) -> SpellTooltip:
    """Distinguish learning, upgrading and max rank. Shift expands the catalog."""
    timing = f"{ability.cast_ticks / 20:g}s cast" if ability.cast_ticks else "Instant"
    rank = f"Rank {ability.rank}" if ability.rank else "Rank 1 preview"
    if ability.required_level is None:
        rank += " (max)"
    elif not ability.rank:
        rank += f" at Lv {ability.required_level}"
    heading = f"{ability.slot}  {ability.name}  ·  {rank}  ·  {ability.mana:g} MP  ·  {ability.duration:g}s CD"
    details = [timing]
    if ability.reach:
        details.append(f"Range {ability.reach:g}")
    if not ability.next_rank:
        details.extend(f"{BONUSES[name]} {value:g}" for name, value in ability.bonuses.items())
    if not extended:
        details.append("Shift for details")
    description = ability.description if extended else ability.guide.summary
    lines = ("  ·  ".join(details), *wrap(description, 58))
    return SpellTooltip(heading, ability.amount, lines, rank_changes(ability))
