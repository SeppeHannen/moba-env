"""Neutral beasts and scenery for the two halves of the basin."""

from math import cos, sin, tau

from sculpt import GOLD, ICE, INK, LIGHT, STEEL, TEAM, Sculpt

BEASTS = {
    "haste_guardian": "409fc9",
    "fury_guardian": "db5b41",
    "bat": "785da1",
    "golem": "817872",
    "boar": "8f5446",
    "lizard": "50915e",
    "ember": "e45334",
    "titan": "6848a1",
}
STRUCTURES = (
    "outer",
    "inner",
    "base",
    "core_tower",
    "barracks",
    "core",
    "stealth",
    "sentry",
    "ruins",
    "fountain",
)


def beast(name: str) -> Sculpt:
    """Shape the guardians, burrowing beasts and winged objectives."""
    model = Sculpt()
    color = BEASTS[name]
    guardian = name in ("golem", "haste_guardian", "fury_guardian", "titan")
    wings = name in ("ember", "bat", "titan")
    model.orb((0, 0, 1.1), (0.89, 1.01, 0.92 if guardian else 0.6), color)
    model.orb((0, -0.55, 1.26), (0.64, 0.42, 0.71), INK)
    model.orb((0, -0.84, 1.43), (0.36, 0.19, 0.38), LIGHT if guardian else color, 6)
    for i in range(5):
        model.taper(
            (0, 0.24 * i, 1.62),
            0.56 - i * 0.055,
            0.2,
            0.01,
            GOLD if guardian else "a0b883",
            (0, 0.43),
        )
    for sign in (-1, 1):
        model.joint = "right" if sign == 1 else "left"
        model.orb((sign * 0.48, 0.18, 0.44), (0.38, 0.47, 0.44), color)
        model.joint = "main" if sign == 1 else "off"
        model.orb((sign * 0.86, -0.14, 1.35), (0.55 if guardian else 0.29, 0.52, 0.52), color)
        model.orb(
            (sign * 0.94, -0.44, 0.68),
            (0.42 if guardian else 0.25, 0.47, 0.55),
            STEEL if guardian else color,
        )
        if wings:
            for j in range(4):
                model.taper(
                    (0.84 * sign, 0.28, 1.34),
                    1.31 - 0.23 * j,
                    0.38,
                    0.01,
                    color if j % 2 == 0 else INK,
                    (sign * (1.15 + j * 0.18), 0.34 + j * 0.66),
                    5,
                )
        if name == "titan":
            for j in range(3):
                model.taper(
                    (sign * 0.83, 0.13 * j, 1.66),
                    1.32 - 0.21 * j,
                    0.21,
                    0.03,
                    ICE,
                    (sign * 0.36, 0.32 + j * 0.56),
                    5,
                )
    model.joint = "body"
    for sign in (-1, 1):
        for j in range(3):
            model.taper(
                (sign * 0.6, 0.36 * j, 1.48),
                0.43 - 0.06 * j,
                0.19,
                0.025,
                STEEL if guardian else "bc935e",
                (sign * 0.81, 0.82),
                5,
            )
        model.joint = "crest"
        model.taper((sign * 0.42, -1.07, 1.78), -0.33, 0.087, 0.014, LIGHT, (0, 0.57), 5)
        model.joint = "body"
    model.joint = "head"
    model.orb((0, -0.54, 1.85), (0.64, 0.73, 0.58), color)
    model.orb((0, -1.04, 1.72), (0.61, 0.33, 0.31), INK)
    for sign in (-1, 1):
        model.orb((0.29 * sign, -1.34, 1.81), (0.125, 0.06, 0.085), LIGHT)
        model.taper(
            (0.415 * sign, -0.6, 2.1),
            0.68 if wings or guardian else 0.29,
            0.156,
            0.01,
            GOLD,
            (sign * 0.58, 0.55),
        )
        if name == "boar":
            model.taper((0.43 * sign, -1.22, 1.36), 0.46, 0.11, 0.015, LIGHT, (sign * 0.48, -0.55))
    if name in ("lizard", "ember"):
        model.joint = "mantle"
        model.taper((0, 0.56, 1.0), 0.78, 0.44, 0.03, color, (0.81, 2.08))
    return model


def monument(name: str) -> Sculpt:
    """Build stepped plinths, crystal relays, paired wards and ruined foundations."""
    model = Sculpt()
    for z, b, t, c in [(0, 1.32, 1.18, INK), (0.19, 1.17, 1.09, STEEL), (0.35, 1.09, 1.0, GOLD)]:
        model.taper((0, 0, z), 0.2, b, t, c)
    if name == "ruins":
        for i in range(7):
            model.orb(
                (cos(i) * 0.78, sin(i) * 0.78, 0.56),
                (0.31, 0.38, 0.2 + 0.12 * cos(i * 4)),
                STEEL,
                5,
            )
        return model
    if name in ("sentry", "stealth"):
        model.taper((0, 0, 0.4), 1.25, 0.67, 0.34, GOLD)
        model.orb((0, 0, 1.9), (1.0, 0.51, 0.65), TEAM)
        model.orb((0, -0.4, 1.9), (0.45, 0.24, 0.45), "fa758e" if name == "sentry" else "72ffcd")
        model.orb((0, -0.61, 1.9), (0.17, 0.075, 0.29), INK)
        return model
    height = {
        "outer": 2.5,
        "inner": 2.62,
        "base": 2.84,
        "core_tower": 2.95,
        "barracks": 0.87,
        "core": 1.66,
        "fountain": 0.67,
    }[name]
    model.taper((0, 0, 0.46), height - 0.46, 1.0, 0.72, "465677")
    model.taper((0, 0, height - 0.32), 0.25, 0.83, 1.02, STEEL)
    model.taper((0, 0, height - 0.07), 0.13, 1.04, 1.0, GOLD)
    count = {
        "outer": 3,
        "inner": 4,
        "base": 5,
        "core_tower": 6,
        "barracks": 4,
        "core": 8,
        "fountain": 10,
    }[name]
    for i in range(count):
        x, y = cos(i * tau / count), sin(i * tau / count)
        model.taper((0.87 * x, 0.87 * y, 0.5), height - 0.3, 0.2, 0.165, "94a5b1")
        model.taper((0.91 * x, 0.91 * y, height), 0.91, 0.24, 0.028, GOLD, (x * 0.23, y * 0.23), 5)
        model.orb((0.91 * x, 0.91 * y, height), (0.18, 0.18, 0.24), TEAM)
        model.taper((1.05 * x, 1.05 * y, 0.42), 0.34, 0.21, 0.17, INK, sides=5)
        model.taper((1.05 * x, 1.05 * y, 0.73), 0.095, 0.175, 0.13, TEAM, sides=5)
        if height > 2.0:
            model.taper((0.89 * x, 0.89 * y, 1.03), height - 1.5, 0.095, 0.073, TEAM, sides=4)
    model.joint = "head"
    model.profile(
        (0, 0, height),
        [(0, 0.08, 0.08), (0.67, 0.61, 0.61), (1.0, 0.55, 0.55), (1.57, 0.02, 0.02)],
        TEAM,
        6,
    )
    model.taper((0, 0, height + 0.68), 0.085, 0.64, 0.62, LIGHT, sides=6)
    return model


def foliage(name: str) -> Sculpt:
    """Author stylized pines, boulders and dense reeds for the map."""
    tree = Sculpt()
    if name == "rock":
        tree.profile(
            (0, 0, 0),
            [(-0.2, 0.98, 1.0), (0.52, 0.9, 0.91), (0.91, 0.67, 0.74), (1.03, 0.47, 0.51)],
            "4c6874",
            6,
            lean=(0.22, 0.13),
        )
        tree.taper((0.22, 0.13, 1.02), 0.08, 0.54, 0.39, "699464", sides=6)
        for i in range(3):
            tree.taper(
                (0.1 + 0.31 * cos(i * 2), 0.2 + 0.34 * sin(i * 2), 1.03),
                0.09,
                0.23,
                0.17,
                "85a05e",
                sides=5,
            )
    elif name == "pine":
        tree.taper((0, 0, 0), 1.4, 0.15, 0.13, "453144")
        for i, c in enumerate(["153e45", "175653", "256e59", "368766", "61a663"]):
            tree.taper(
                (0, 0, 0.44 + i * 0.39),
                1.06 - i * 0.045,
                1.09 - i * 0.155,
                0.04,
                c,
                (0.12 * cos(i), 0.08),
                7,
            )
            for k in range(3):
                a = tau * k / 3 + i * 1.73
                spread = 0.67 - 0.105 * i
                tree.taper(
                    (spread * cos(a), spread * sin(a), 0.36 + i * 0.39),
                    0.72,
                    spread * 0.68,
                    0.03,
                    c,
                    (-0.37 * cos(a), -0.37 * sin(a)),
                    5,
                )
    else:
        for i in range(11):
            a = i * 2.39
            tree.taper(
                (cos(a) * 0.56, sin(a) * 0.56, 0),
                1.3 + 0.38 * sin(i * 9),
                0.29,
                0.018,
                ("6b993d", "8faa49", "416e35")[i % 3],
                (0.32 * cos(a), 0.31 * sin(a)),
                4,
            )
    return tree
