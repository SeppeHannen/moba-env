"""Paint original icons and portrait crops into one lossless, indexed atlas."""

import json
import sys
from math import cos, sin, tau
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "python/moba_env/arena/assets"
sys.path.insert(0, str(ASSETS.parent))
from spells import SPELLS, Style

ITEMS = {
    "iron_blade": ("a5c4db", "blade"),
    "apprentice_tome": ("be7df6", "book"),
    "quick_dagger": ("60d59c", "fang"),
    "padded_vest": ("b58266", "plates"),
    "woven_cloak": ("6f90da", "cloak"),
    "vitality_gem": ("fc395c", "gem"),
    "mana_crystal": ("33c8ff", "gem"),
    "boots": ("e69151", "boot"),
    "warcleaver": ("e04542", "axe"),
    "stormbow": ("e6c95d", "bow"),
    "archmage_staff": ("a863fa", "wand"),
    "focus_orb": ("61d9f3", "orbit"),
    "bastion_plate": ("7394b8", "shield"),
    "null_mantle": ("9253b7", "cloak"),
    "spirit_charm": ("64e4ae", "lotus"),
    "health_potion": ("f0325e", "bottle"),
    "sentry_ward": ("ec608e", "eye"),
    "forge_hammer": ("ff9c43", "hammer"),
    "gale_knife": ("65edf7", "fang"),
    "sun_codex": ("ffbd4f", "book"),
    "moon_chalice": ("8793ff", "bottle"),
    "stone_guard": ("ce985a", "shield"),
    "veil_hood": ("43dec8", "cloak"),
    "rain_bell": ("40b8fc", "lotus"),
    "wind_string": ("96e25d", "bow"),
    "glass_dial": ("fcc578", "orbit"),
    "rune_mail": ("9689fa", "plates"),
    "ash_pike": ("ff7549", "arrow"),
    "tempest_edge": ("4fffc3", "blade"),
    "dawn_splitter": ("ffd465", "rift"),
    "frost_lens": ("7fe8ff", "eye"),
    "night_bloom": ("e56fff", "lotus"),
    "spark_needle": ("fb72ad", "bolt"),
    "ironroot": ("7ddba4", "plates"),
    "tide_beacon": ("44dbfc", "wand"),
    "blood_banner": ("ff567a", "rush"),
}
# The large interior facets keep a recognizable outline after downsampling.
SHAPES = {
    "hammer": [(15, 77), (46, 46), (27, 27), (44, 11), (88, 55), (69, 73), (55, 57), (27, 89)],
    "plates": [
        (8, 28),
        (33, 14),
        (50, 32),
        (67, 14),
        (92, 28),
        (77, 45),
        (74, 78),
        (50, 90),
        (26, 78),
        (23, 45),
    ],
    "rush": [(7, 85), (33, 43), (9, 44), (87, 12), (65, 82), (57, 58)],
    "rift": [(12, 86), (8, 52), (34, 67), (28, 15), (60, 60), (84, 24), (90, 84)],
    "fang": [(10, 89), (39, 45), (28, 32), (89, 10), (58, 48), (61, 60)],
    "bolt": [(56, 7), (88, 7), (55, 40), (79, 40), (19, 94), (40, 55), (18, 55)],
    "blink": [(13, 50), (48, 6), (44, 40), (92, 35), (50, 92), (57, 58)],
    "arrow": [(9, 77), (52, 35), (29, 30), (92, 8), (72, 74), (66, 47), (23, 91)],
    "shield": [(12, 25), (50, 9), (88, 25), (78, 69), (50, 92), (22, 69)],
    "blade": [
        (11, 83),
        (30, 62),
        (15, 48),
        (38, 52),
        (68, 17),
        (91, 9),
        (81, 34),
        (48, 62),
        (52, 85),
        (37, 71),
        (18, 92),
    ],
    "cross": [
        (38, 10),
        (62, 10),
        (62, 38),
        (90, 38),
        (90, 62),
        (62, 62),
        (62, 90),
        (38, 90),
        (38, 62),
        (10, 62),
        (10, 38),
        (38, 38),
    ],
    "heart": [(50, 87), (9, 43), (17, 19), (37, 14), (50, 30), (67, 13), (88, 21), (92, 43)],
    "gem": [(12, 35), (29, 13), (68, 13), (88, 35), (50, 90)],
    "book": [
        (13, 19),
        (39, 21),
        (50, 33),
        (61, 21),
        (87, 19),
        (88, 74),
        (66, 76),
        (50, 86),
        (34, 76),
        (12, 74),
    ],
    "cloak": [(8, 82), (32, 34), (40, 12), (60, 12), (68, 34), (92, 82), (59, 73), (44, 90)],
    "boot": [(38, 13), (73, 16), (62, 55), (87, 71), (84, 83), (15, 83), (16, 65), (32, 51)],
    "axe": [(10, 85), (50, 41), (25, 28), (51, 9), (88, 46), (72, 75), (59, 52), (22, 93)],
    "bottle": [(36, 12), (64, 12), (60, 36), (83, 58), (72, 84), (28, 84), (17, 58), (40, 36)],
    "wand": [(11, 83), (53, 33), (46, 15), (78, 10), (89, 39), (62, 45), (21, 92)],
}


def icon(style: Style) -> Image.Image:
    """Paint a luminous emblem with a hard silhouette and a two-tone beveled face."""
    color = style.tint

    def tint(amount: float) -> tuple[int, ...]:
        """Scale the base pigment for reflected highlights."""
        return tuple(min(255, round(value * amount)) for value in color)

    image = Image.new("RGB", (300, 300))
    draw = ImageDraw.Draw(image)
    for i in range(80, 0, -1):
        radius = 3 * i
        draw.ellipse(
            (137 - radius, 173 - radius, 137 + radius, 173 + radius),
            fill=tint(0.08 + 0.52 * (1 - i / 80) ** 2),
        )

    def path(points: list[tuple[float, float]], width: int, fill: tuple[int, ...]) -> None:
        """Stroke an open path in hundredths of the tile."""
        draw.line([(3 * x, 3 * y) for x, y in points], fill=fill, width=width * 3, joint="curve")

    for j in range(5):
        path([(0, 50 + j * 12), (90, 2 + j * 9)], 1, tint(0.36))
    light = (255, 247, 193)
    motif = style.motif
    if motif in SHAPES:
        poly = [(x * 3, y * 3) for x, y in SHAPES[motif]]
        draw.polygon(poly, fill=tint(0.71), outline=(11, 15, 34), width=10)
        for i in range(0, len(poly) - 1, 2):
            a, b = poly[i], poly[i + 1]
            draw.polygon(
                [a, b, ((a[0] + b[0] + 150) / 3, (a[1] + b[1] + 150) / 3)], fill=tint(1.13)
            )
        draw.line([*poly, poly[0]], light, 7, joint="curve")
    elif motif in ("bow", "eye", "focus", "orbit", "spin", "chains"):
        for i in range(3 if motif == "chains" else 1):
            x = 150 + (i - 1) * 73 if motif == "chains" else 150
            y = 300 - x
            r = 64 if motif == "chains" else 108
            h = r // 2 if motif == "eye" else r
            draw.arc(
                (x - r, y - h, x + r, y + h),
                -36 if motif == "spin" else 0,
                274 if motif == "spin" else 360,
                color,
                width=21,
            )
        if motif == "bow":
            path([(19, 20), (81, 79), (19, 78), (81, 20)], 5, light)
        else:
            draw.ellipse((96, 96, 204, 204), fill=color, outline=light, width=8)
            draw.ellipse((137, 107, 163, 193), fill=tint(0.17))
            if motif == "focus":
                path([(50, 3), (50, 29)], 6, light)
                path([(50, 71), (50, 97)], 6, light)
    elif motif in ("claw", "volley"):
        for i in (-1, 0, 1):
            path(
                [(27 + i * 14, 81 + i * 8), (48 + i * 16, 51 + i * 10), (75 + i * 13, 14 + i * 10)],
                9,
                color,
            )
            path([(40 + i * 15, 61 + i * 8), (75 + i * 13, 14 + i * 10)], 3, light)
            if motif == "volley":
                path(
                    [
                        (58 + i * 13, 16 + i * 10),
                        (75 + i * 13, 14 + i * 10),
                        (75 + i * 13, 31 + i * 10),
                    ],
                    4,
                    light,
                )
    else:
        count = {"spark": 4, "thorn": 9, "stars": 5, "lotus": 7}[motif]
        for j in range(count):
            angle = tau * j / count - tau / 4
            path(
                [
                    (50, 50),
                    (50 + 21 * cos(angle + 0.55), 50 + 21 * sin(angle + 0.55)),
                    (50 + 42 * cos(angle), 50 + 42 * sin(angle)),
                    (50 + 21 * cos(angle - 0.45), 50 + 21 * sin(angle - 0.45)),
                    (50, 50),
                ],
                5,
                color,
            )
        draw.ellipse((111, 111, 189, 189), fill=light)
    return image.resize((96, 96), Image.Resampling.LANCZOS)


def portrait(mesh: np.ndarray, color: tuple[int, int, int]) -> Image.Image:
    """Light an angled head-and-shoulders pose from the actual game mesh."""
    image = Image.new("RGB", (384, 384), (13, 32, 49))
    draw = ImageDraw.Draw(image)
    vertices = mesh.reshape(-1, 3, 10)
    for tri in sorted(
        vertices, key=lambda t: -t[:, 1].mean() + 0.32 * t[:, 0].mean(), reverse=False
    ):
        pigment = tri[0, 6:9]
        if pigment[0] < 0:
            pigment = np.array(color) / 255
        light = 0.77 + 0.44 * np.dot(tri[0, 3:6], (-0.54, -0.56, 0.64))
        fill = tuple(np.clip(pigment * light * 255, 0, 255).astype(int))
        draw.polygon(
            [
                (192 + 203 * (x - 0.3 * y), 195 - 203 * (z - 2.02 + 0.14 * y))
                for x, y, z in tri[:, :3]
            ],
            fill=fill,
        )
    return image.resize((96, 96), Image.Resampling.LANCZOS)


def main() -> None:
    """Write keyed tiles for all player actions, shop items and portraits."""
    tiles = {name: icon(style) for name, style in SPELLS.items()}
    for key, (color, motif) in ITEMS.items():
        tiles[key] = icon(Style(tuple(bytes.fromhex(color)), motif))
    with np.load(ASSETS / "figures.npz") as meshes:
        for key in ("gravel", "thorn", "vesper", "quill", "mender"):
            tiles[key] = portrait(meshes[key], (59, 196, 254))
    atlas = Image.new("RGB", (9 * 96, ((len(tiles) + 8) // 9) * 96))
    positions = {}
    for i, (name, tile) in enumerate(tiles.items()):
        pos = (i % 9 * 96, i // 9 * 96)
        atlas.paste(tile, pos)
        positions[name] = pos
    atlas.save(ASSETS / "icons.png")
    (ASSETS / "icons.json").write_text(json.dumps(positions, indent=2) + "\n")


if __name__ == "__main__":
    main()
