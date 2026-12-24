"""Dawn Basin characters. Each silhouette is designed for the angled game camera."""

from math import cos, sin, tau

from sculpt import GOLD, ICE, INK, LIGHT, STEEL, TEAM, Sculpt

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
    hero = Sculpt()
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
    hero.joint = "main"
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
    return hero
