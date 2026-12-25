"""Dawn Basin characters. Each silhouette is designed for the angled game camera."""

from math import cos, sin, tau

from sculpt import GOLD, ICE, INK, LIGHT, STEEL, TEAM, Sculpt

CHAMPION_ACCENTS = {
    "gravel": "aadfff",
    "thorn": "b6fd88",
    "vesper": "ee9bff",
    "quill": "ffbf63",
    "mender": "69ffdf",
}

CLOTH = {
    "gravel": "496481",
    "thorn": "2d8965",
    "vesper": "8254cd",
    "quill": "c84740",
    "mender": "e5dfbf",
    "melee": "51637c",
    "caster": "525385",
    "siege": "6d4e4b",
    "super": "49445e",
}


def adventurer(name: str) -> Sculpt:
    """Build the articulated figure, mantle, armor, helmet and signature weapon."""
    hero = Sculpt(rounded_sides=16 if name in CHAMPION_ACCENTS else 8)
    cloth = CLOTH[name]
    heavy = name in ("gravel", "super", "siege")
    mage = name in ("vesper", "mender", "caster")
    width = 0.64 if heavy else 0.45
    hero.profile(
        (0, 0, 0),
        [(0.66, 0.47, 0.33), (1, 0.35, 0.3), (1.54, width, 0.39), (1.72, 0.38, 0.32)],
        cloth,
    )
    hero.taper((0, 0, 0.92), 0.15, 0.42, 0.4, INK, depth=0.84)
    hero.orb((0, -0.36, 1), (0.14, 0.08, 0.13), GOLD)
    hero.orb((0, -0.33, 1.44), (0.26, 0.13, 0.26), TEAM, 6)
    hero.joint = "mantle"
    hero.taper((0, 0.24, 1.57), -1.28, 0.38, 0.85 if mage else 0.58, TEAM, (0, -0.47), depth=0.24)
    hero.taper((0, 0.22, 1.56), -1.11, 0.41, 0.69, cloth, (0, -0.57), depth=0.24)
    for sign in (-1, 1):
        hero.joint = "left" if sign < 0 else "right"
        hero.taper((sign * 0.23, 0, 0.26), 0.65, 0.18, 0.21, INK, (-sign * 0.09, 0))
        hero.orb((sign * 0.28, -0.09, 0.19), (0.226, 0.34, 0.2), STEEL if heavy else "49334a")
        hero.taper((sign * 0.26, 0, 0.27), 0.11, 0.21, 0.23, GOLD)
        hero.joint = "off" if sign < 0 else "main"
        hero.taper(
            (sign * 0.49, 0, 1.49), -0.6, 0.19, 0.15, STEEL if heavy else INK, (-sign * 0.31, 0.53)
        )
        hero.orb((sign * 0.68, -0.35, 0.93), (0.18, 0.19, 0.21), "603f42")
        radius = 0.43 if heavy else 0.27
        hero.taper((sign * 0.55, 0, 1.38), 0.15, radius, radius * 0.94, GOLD)
        hero.orb((sign * 0.56, 0, 1.58), (radius, radius, 0.295), TEAM if heavy else cloth)
        if name in ("thorn", "gravel", "super"):
            hero.taper((sign * 0.65, 0.05, 1.65), 0.53, 0.145, 0.009, LIGHT, (sign * 0.55, 0.26), 5)
    hero.joint = "head"
    hero.orb((0, 0, 1.99), (0.44, 0.4, 0.46), INK if heavy or mage else "b86c50")
    hero.orb((0, -0.24, 2.05), (0.407, 0.263, 0.20), INK)
    for sign in (-1, 1):
        hero.orb((sign * 0.17, -0.478, 2.09), (0.092, 0.04, 0.055), LIGHT if heavy else ICE, 5)
    if name in ("vesper", "caster"):
        hero.taper((0, 0, 2.22), 0.09, 0.69, 0.65, GOLD)
        hero.profile(
            (0, 0, 2.3),
            [(0, 0.67, 0.67), (0.055, 0.48, 0.48), (0.34, 0.32, 0.32), (0.73, 0.055, 0.05)],
            cloth,
            9,
            lean=(0.38, 0.22),
        )
        hero.orb((0.29, 0.17, 3.0), (0.11, 0.11, 0.14), ICE)
    elif name == "mender":
        hero.orb((0, 0.16, 2.16), (0.51, 0.43, 0.48), "f7de9a")
        for i in range(9):
            a = tau * i / 9
            hero.orb(
                (0.6 * cos(a), 0.33 * sin(a), 2.72),
                (0.078, 0.08, 0.14 if i % 2 else 0.21),
                LIGHT,
                5,
            )
    elif name == "thorn":
        hero.orb((0, 0.08, 2.24), (0.48, 0.44, 0.28), "294537")
        for sign in (-1, 1):
            hero.taper((0.27 * sign, 0, 2.24), 0.69, 0.13, 0.034, GOLD, (sign * 0.5, 0.34), 6)
            hero.taper((0.39 * sign, 0.1, 2.48), 0.26, 0.092, 0.01, LIGHT, (sign * 0.91, 0), 5)
    else:
        hero.orb((0, 0.015, 2.26), (0.5, 0.46, 0.29), STEEL if heavy else cloth)
        hero.taper((0, 0, 2.135), 0.105, 0.51, 0.5, GOLD, depth=0.94)
        hero.taper(
            (0, -0.02, 2.42), 0.46, 0.21, 0.044, TEAM if heavy else "ff9352", (0, 1.2), 6, 1.33
        )
    hero.joint = "grip"
    if mage:
        hero.taper((0.74, -0.45, 0.16), 1.96, 0.053, 0.065, GOLD)
        hero.taper((0.74, -0.45, 2.0), 0.19, 0.1, 0.26, LIGHT)
        hero.orb(
            (0.74, -0.45, 2.37), (0.19, 0.19, 0.29), "6bfff1" if name == "mender" else "ef86ff", 5
        )
    elif name == "quill":
        for sign in (-1, 1):
            hero.taper((0.7, -0.49, 1.1), sign * 0.85, 0.11, 0.05, GOLD, (0, sign * 0.55), 6)
            hero.taper((0.7, -0.05, 1.1), sign * 0.86, 0.019, 0.016, ICE)
        hero.taper((-0.42, 0.32, 1.2), 1.03, 0.22, 0.21, "724335", (-0.23, 0.1))
    elif name == "thorn":
        for side in (-1, 1):
            hero.joint = "main" if side == 1 else "off"
            for j in range(3):
                hero.taper(
                    (side * (0.57 + j * 0.13), -0.44, 1.0), 0.29, 0.07, 0.009, ICE, (0, -2.15), 5
                )
    elif heavy:
        hero.taper((0.74, -0.42, 0.51), 1.12, 0.088, 0.08, "9b6343")
        hero.taper((0.74, -0.42, 1.43), 0.52, 0.38, 0.42, STEEL, sides=4, depth=1.65)
        hero.taper((0.74, -0.42, 1.63), 0.14, 0.43, 0.44, GOLD, sides=4, depth=1.64)
        hero.joint = "off"
        hero.orb((-0.79, -0.54, 1.1), (0.48, 0.18, 0.61), GOLD, 6)
        hero.orb((-0.79, -0.63, 1.1), (0.41, 0.16, 0.53), TEAM, 6)
    else:
        hero.taper((0.7, -0.39, 1.01), 0.98, 0.14, 0.012, ICE, (0, -0.53), 4)
        hero.taper((0.7, -0.41, 1.02), 0.09, 0.29, 0.26, GOLD, depth=0.34)
    if name == "siege":
        hero.joint = "body"
        for side in (-1, 1):
            hero.orb((side * 0.8, 0, 0.5), (0.27, 0.58, 0.58), INK)
        hero.taper((0, 0, 0.96), 0.49, 0.4, 0.48, STEEL, (0, -3.45))
        hero.taper((0, -1.7, 1.46), 0.08, 0.52, 0.52, GOLD, (0, -3.45))
    regalia(hero, name)
    if name in CHAMPION_ACCENTS:
        finery(hero, name)
    return hero


def regalia(hero: Sculpt, name: str) -> None:
    """Break up the overhead silhouette with a team crest and distinct weapon profile."""
    hero.joint = "crest"
    if name == "caster":
        # A floating diamond, visible above the staff even in a crowded rank.
        hero.profile(
            (0, 0, 2.49), [(0, 0.11, 0.11), (0.34, 0.51, 0.51), (0.77, 0.03, 0.03)], TEAM, 4
        )
        hero.taper((0, 0, 2.81), 0.072, 0.53, 0.49, LIGHT, sides=4)
    if name in ("melee", "gravel", "super"):
        for i in range(-1, 2):
            hero.taper(
                (0.12 * i, 0, 2.31), 0.49 - 0.08 * abs(i), 0.18, 0.065, TEAM, (0.39 * i, 1.22), 5
            )
        hero.joint = "off"
        if name == "melee":
            hero.profile(
                (-0.71, -0.53, 0.5),
                [(0, 0.05, 0.05), (0.33, 0.48, 0.14), (0.99, 0.4, 0.11), (1.2, 0.19, 0.08)],
                GOLD,
                6,
            )
            hero.orb((-0.71, -0.64, 1.17), (0.38, 0.09, 0.43), TEAM, 6)
        else:
            hero.orb((-0.79, -0.77, 1.14), (0.21, 0.09, 0.25), LIGHT)
            hero.joint = "grip"
            for side in (-1, 1):
                hero.taper(
                    (0.74, -0.42 + side * 0.52, 1.55), 0.28, 0.19, 0.03, ICE, (0, side * 1.35), 5
                )
    if name == "super":
        hero.joint = "body"
        for sign in (-1, 1):
            hero.taper((sign * 0.58, 0.35, 1.38), 1.85, 0.055, 0.042, GOLD)
            hero.taper((sign * 0.58, 0.35, 2.37), 0.78, 0.26, 0.23, TEAM, (sign * 0.35, 0), 4, 0.3)
    if name == "siege":
        hero.joint = "body"
        hero.taper((0, -1.7, 1.55), 0.09, 0.35, 0.34, INK, (0, -3.45), 8)
        for side in (-1, 1):
            hero.orb((side * 0.99, 0, 0.5), (0.12, 0.39, 0.39), GOLD)
            hero.orb((side * 1.07, 0, 0.5), (0.11, 0.29, 0.29), TEAM)
    if name == "quill":
        for i in range(4):
            hero.taper(
                (0, 0.26, 2.31),
                0.34 + i * 0.09,
                0.16,
                0.012,
                ("ffc660", "bb3f4a")[i % 2],
                (0.42 * i - 1, 1.78),
                6,
            )
        hero.joint = "body"
        for i in range(3):
            hero.taper((-0.56 + 0.12 * i, 0.37, 1.8), 0.76, 0.045, 0.09, ICE, (-0.31, 0.41), 4)
    if name == "thorn":
        for sign in (-1, 1):
            for i in range(3):
                hero.taper(
                    (0.29 * sign, 0.11, 2.28),
                    0.48 - 0.08 * i,
                    0.17,
                    0.01,
                    ("8fe97b", "55b48a", "29745a")[i],
                    (sign * (0.9 + 0.3 * i), i * 0.85),
                    5,
                )
    if name in ("vesper", "mender"):
        hero.joint = "grip"
        for sign in (-1, 1):
            hero.taper((0.74, -0.45, 2.06), 0.58, 0.11, 0.025, GOLD, (sign * 0.55, 0), 5)
        hero.joint = "crest"
        if name == "vesper":
            hero.taper((0.04, 0.02, 2.37), 0.13, 0.53, 0.49, TEAM, (0.38, 0.22), 9)
            hero.orb((0, -0.49, 2.41), (0.135, 0.065, 0.17), LIGHT, 5)
        else:
            for i in range(12):
                a = tau * i / 12
                hero.orb(
                    (0.72 * cos(a), 0.48 * sin(a), 2.65),
                    (0.13, 0.1, 0.07),
                    TEAM if i % 3 == 0 else GOLD,
                    5,
                )
    hero.joint = "mantle"
    for side in (-1, 1):
        hero.taper((side * 0.32, 0.37, 1.52), -1.11, 0.075, 0.039, GOLD, (-side * 0.28, -0.48), 5)


def finery(hero: Sculpt, name: str) -> None:
    """Finish the pieces seen from above and behind while following a champion."""
    accent = CHAMPION_ACCENTS[name]
    mantle_and_cuffs(hero, name, accent)
    signature_details(hero, name, accent)


def mantle_and_cuffs(hero: Sculpt, name: str, accent: str) -> None:
    """Add layered cloak folds, an enamel clasp and team bands around the wrists."""
    hero.joint = "mantle"
    for side in (-1, 1):
        for index in range(3):
            offset = side * (0.075 + index * 0.125)
            hero.profile(
                (offset, 0.43, 1.53),
                [(-1.26 + index * 0.08, 0.018, 0.018), (-1.04, 0.16, 0.1), (0, 0.087, 0.065)],
                (CLOTH[name], TEAM, CLOTH[name])[index],
                10,
                lean=(-offset, -0.5),
            )
    hero.orb((0, 0.71, 1.09), (0.24, 0.1, 0.29), GOLD)
    hero.orb((0, 0.79, 1.09), (0.16, 0.075, 0.21), accent, 5)
    for side in (-1, 1):
        hero.joint = "main" if side > 0 else "off"
        hero.taper((side * 0.63, -0.23, 1.05), 0.17, 0.2, 0.225, GOLD, (-side * 0.2, 0.57), 12)
        hero.taper((side * 0.63, -0.23, 1.09), 0.09, 0.221, 0.235, TEAM, (-side * 0.2, 0.57), 12)


def signature_details(hero: Sculpt, name: str, accent: str) -> None:
    """Distinguish each champion by headgear, wings or weapon in the overhead view."""
    hero.joint = "crest"
    if name == "vesper":
        # A tilted double brim, fluted crown and luminous star at the tip.
        hero.profile(
            (0, 0, 2.18), [(0, 0.54, 0.5), (0.06, 0.83, 0.76), (0.14, 0.59, 0.54)], "48267c", 24
        )
        hero.taper((0, 0, 2.23), 0.04, 0.84, 0.82, GOLD, sides=24, depth=0.93)
        hero.profile(
            (0.08, 0.046, 2.47),
            [(0, 0.49, 0.48), (0.08, 0.436, 0.43), (0.35, 0.24, 0.23), (0.54, 0.075, 0.07)],
            "7941c5",
            18,
            lean=(0.38, 0.22),
        )
        hero.taper((0.1, 0.06, 2.53), 0.045, 0.46, 0.44, GOLD, (0.38, 0.22), 18)
        hero.orb((0.29, 0.17, 3.04), (0.125, 0.125, 0.155), accent)
    elif name == "mender":
        for side in (-1, 1):
            for index in range(4):
                hero.profile(
                    (side * 0.47, 0.18, 1.74),
                    [(0, 0.09, 0.07), (0.35, 0.18, 0.085), (0.86 - index * 0.12, 0.014, 0.02)],
                    LIGHT if index % 2 else ICE,
                    8,
                    lean=(side * (0.5 + index * 0.35), 0.24 + index * 0.35),
                )
    elif name == "thorn":
        for side in (-1, 1):
            hero.taper((side * 0.24, 0.12, 2.45), 0.49, 0.16, 0.018, accent, (side * 0.6, 0.16), 6)
            hero.orb((side * 0.42, -0.12, 2.11), (0.118, 0.24, 0.22), "246b57")
    elif name == "quill":
        hero.joint = "grip"
        for side in (-1, 1):
            hero.taper(
                (0.7, -0.044, 1.1 + side * 0.84),
                side * 0.35,
                0.084,
                0.01,
                accent,
                (0, -side * 0.56),
                8,
            )
            hero.taper(
                (0.7, -0.32, 1.1 + side * 0.26),
                side * 0.38,
                0.097,
                0.046,
                "b12c35",
                (0, side * 0.57),
                10,
            )
        hero.orb((0.7, -0.59, 1.1), (0.13, 0.08, 0.18), TEAM)
    elif name == "gravel":
        hero.joint = "grip"
        for side in (-1, 1):
            hero.orb((0.74 + side * 0.32, -0.42, 1.69), (0.12, 0.26, 0.2), accent, 6)
        hero.joint = "head"
        hero.profile(
            (0, 0, 2.36), [(0, 0.47, 0.45), (0.12, 0.37, 0.34), (0.23, 0.14, 0.11)], "97aabd", 16
        )
        hero.taper((0, -0.48, 1.92), 0.53, 0.057, 0.098, GOLD, (0, 0.1), 8)
