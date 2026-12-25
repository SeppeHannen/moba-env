"""Compose concise spell text and upgrade comparisons from a single seat snapshot."""

from dataclasses import dataclass
from textwrap import wrap
from typing import NamedTuple

from .layout import Box, Layout, contains
from .view import Ability, SpellAmount, SummonerSpell, View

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
    "champion_or_monster_heal": "Champ/monster heal",
}


class RankRow(NamedTuple):
    label: str
    cells: tuple[str, ...]


@dataclass(frozen=True)
class SpellTooltip:
    slot: str
    name: str
    status: str
    timing: str
    lines: tuple[str, ...]
    amount: SpellAmount | None
    rank: int
    rows: tuple[RankRow, ...]


def number(value: float) -> str:
    """Keep fractional stats readable without changing the underlying values."""
    return f"{value:.2f}".rstrip("0").rstrip(".")


def spell_formula(amount: SpellAmount) -> tuple[str, ...]:
    """Format the engine's raw result and keep conditional damage separate."""
    stat = STAT_NAMES[amount.stat]
    label = AMOUNTS[amount.kind]
    lines = [
        f"{label}    {amount.base:g} + {amount.ratio:g} × {number(amount.stat_value)} {stat} = {number(amount.total)}"
    ]
    if amount.pulses > 1:
        lines.append(f"{amount.pulses} pulses   ·   {number(amount.per_pulse)} per pulse")
    if amount.missing_health_ratio:
        lines.append(f"Plus {amount.missing_health_ratio:g} × target's missing HP on contact")
    return tuple(lines)


def rank_rows(ability: Ability) -> tuple[RankRow, ...]:
    """Keep a single column per rank even before learning and after maxing the spell."""
    ranks = ability.progression
    rows = [
        RankRow("Rank", tuple(str(r.rank) for r in ranks)),
        RankRow("Required level", tuple(map(str, ability.guide.rank_levels))),
    ]
    if ability.amount:
        amounts = tuple(r.amount for r in ranks if r.amount is not None)
        rows.append(RankRow(AMOUNTS[ability.amount.kind], tuple(number(a.total) for a in amounts)))
        if ability.amount.missing_health_ratio:
            rows.append(
                RankRow("Missing HP", tuple(f"{a.missing_health_ratio:.0%}" for a in amounts))
            )
    for key in ability.bonuses:
        rows.append(RankRow(BONUSES[key], tuple(number(r.bonuses[key]) for r in ranks)))
    rows.append(RankRow("Cooldown", tuple(f"{r.duration:g}s" for r in ranks)))
    rows.append(RankRow("Mana", tuple(number(r.mana) for r in ranks)))
    return tuple(rows)


def ability_tooltip(ability: Ability, extended: bool) -> SpellTooltip:
    """Put the current calculation above the same complete table at every rank."""
    timing = [f"{ability.cast_ticks / 20:g}s cast" if ability.cast_ticks else "Instant"]
    if ability.reach:
        timing.append(f"Range {ability.reach:g}")
    status = f"Rank {ability.rank} / {len(ability.progression)}"
    if not ability.rank:
        status = "Rank 1 preview"
    elif ability.required_level is None:
        status = "Max rank"
    description = ability.description if extended else ability.guide.summary
    return SpellTooltip(
        ability.slot,
        ability.name,
        status,
        "   ·   ".join(timing),
        tuple(wrap(description, 63)),
        ability.amount,
        ability.rank,
        rank_rows(ability),
    )


def summoner_tooltip(spell: SummonerSpell, level: int, description: str) -> SpellTooltip:
    """Show the summoner's level-scaled effect without a champion rank table."""
    return SpellTooltip(
        spell.slot,
        spell.name.title(),
        f"Level {level}",
        "Summoner spell",
        tuple(wrap(description, 63)),
        spell.amount,
        0,
        (),
    )


def hovered_ability(view: View) -> SpellTooltip | None:
    """Resolve the same ability or upgrade hover for HUD painting and label masks."""
    if view.shopping or "tab" in view.held:
        return None
    layout = Layout(view.camera.display)
    for index, ability in enumerate(view.player.abilities):
        hover = contains(layout.skill(index), view.cursor)
        upgrade = view.player.can_upgrade(ability) and contains(layout.upgrade(index), view.cursor)
        if hover or upgrade:
            return ability_tooltip(ability, "shift" in view.held)
    return None


def tooltip_bottom(view: View) -> float:
    """Reserve room above the skill tray for cast and recall bars."""
    offset = 102
    player = view.player
    if player.champion.motion and player.champion.motion.casting:
        offset += 28
    if player.recall is not None:
        offset += 50
    height = view.camera.display.height
    return height - offset * height / 540


def spell_bounds(view: View, card: SpellTooltip) -> Box:
    """Fit the complete tooltip above the tray without needing a graphics context."""
    display = view.camera.display
    formula = spell_formula(card.amount) if card.amount else ()
    height = 67 + len(card.lines) * 17 + len(formula) * 23 + len(card.rows) * 18
    bottom = tooltip_bottom(view)
    scale = min(max(display.height / 540, 0.46), bottom / height)
    width = round(460 * scale)
    return (
        (display.width - width) // 2,
        round(bottom - height * scale),
        width,
        round(height * scale),
    )
