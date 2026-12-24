"""Color and shape motifs shared by spell previews, cast bursts and icon art."""

from dataclasses import dataclass


@dataclass(frozen=True)
class Style:
    tint: tuple[int, int, int]
    motif: str


SPELLS = {
    "Shatter Strike": Style((255, 176, 69), "hammer"),
    "Stone Skin": Style((136, 212, 255), "plates"),
    "Charge": Style((252, 143, 60), "rush"),
    "Landslide": Style((255, 212, 110), "rift"),
    "Lunge": Style((125, 244, 151), "fang"),
    "Bramble": Style((82, 224, 128), "thorn"),
    "Hamstring": Style((255, 92, 93), "claw"),
    "Hunt": Style((255, 163, 43), "eye"),
    "Arc Bolt": Style((135, 219, 255), "bolt"),
    "Gravity Well": Style((191, 125, 255), "orbit"),
    "Blink": Style((68, 234, 255), "blink"),
    "Starfall": Style((236, 155, 255), "stars"),
    "Volley": Style((255, 191, 91), "volley"),
    "Focus": Style((255, 227, 137), "focus"),
    "Tumble": Style((80, 233, 200), "spin"),
    "Longshot": Style((255, 103, 74), "arrow"),
    "Bind": Style((93, 236, 230), "chains"),
    "Mend": Style((84, 255, 162), "cross"),
    "Bulwark": Style((129, 185, 255), "shield"),
    "Sanctuary": Style((134, 255, 211), "lotus"),
    "Heal": Style((111, 255, 145), "heart"),
    "Smite": Style((255, 143, 56), "blade"),
    "Flash": Style((255, 236, 78), "spark"),
}
