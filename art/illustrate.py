"""Compile the two illustrated source sheets and Blender portraits into the HUD atlas."""

import json
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

ASSETS = Path(__file__).resolve().parents[1] / "python/moba_env/arena/assets"

# Cell addresses belong to the artwork, independent of shop and ability ordering.
EQUIPMENT = (
    ("iron_blade", "apprentice_tome", "quick_dagger", "padded_vest", "woven_cloak", "vitality_gem"),
    ("mana_crystal", "boots", "warcleaver", "stormbow", "archmage_staff", "focus_orb"),
    (
        "bastion_plate",
        "null_mantle",
        "spirit_charm",
        "health_potion",
        "sentry_ward",
        "forge_hammer",
    ),
    ("gale_knife", "sun_codex", "moon_chalice", "stone_guard", "veil_hood", "rain_bell"),
    ("wind_string", "glass_dial", "rune_mail", "ash_pike", "tempest_edge", "dawn_splitter"),
    ("frost_lens", "night_bloom", "spark_needle", "ironroot", "tide_beacon", "blood_banner"),
)
SPELLS = (
    ("Shatter Strike", "Stone Skin", "Charge", "Landslide", "Lunge"),
    ("Bramble", "Hamstring", "Hunt", "Arc Bolt", "Gravity Well"),
    ("Blink", "Starfall", "Volley", "Focus", "Tumble"),
    ("Longshot", "Bind", "Mend", "Bulwark", "Sanctuary"),
    ("Heal", "Smite", "Flash", "", ""),
)


def tiles_from_sheet(filename: str, grid: tuple[tuple[str, ...], ...]) -> dict[str, Image.Image]:
    """Pack named square cells, omitting unused cells and their painted seams."""
    tiles = {}
    with Image.open(Path(__file__).with_name(filename)) as sheet:
        if sheet.width != sheet.height or any(len(row) != len(grid) for row in grid):
            raise ValueError(f"Expected a square icon sheet and index for {filename}")
        side = sheet.width / len(grid)
        for row, names in enumerate(grid):
            for column, name in enumerate(names):
                if not name:
                    continue
                left, top = round(column * side), round(row * side)
                cell = sheet.crop(
                    (left + 3, top + 3, left + round(side) - 3, top + round(side) - 3)
                )
                tiles[name] = cell.resize((96, 96), Image.Resampling.LANCZOS)
    return tiles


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
    tiles = tiles_from_sheet("spells.png", SPELLS)
    tiles.update(tiles_from_sheet("equipment.png", EQUIPMENT))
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
