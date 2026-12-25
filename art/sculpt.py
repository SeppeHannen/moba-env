"""Small Blender mesh primitives for the hand-authored facets of the Dawn Basin."""

from dataclasses import dataclass, field
from math import cos, sin, tau

import bpy

Point = tuple[float, float, float]
Color = str
TEAM = "TEAM"
GOLD = "f3b95d"
LIGHT = "ffe6a1"
INK = "222239"
STEEL = "74869c"
ICE = "c1eceb"

# Joint origins in character space. Forward is negative Y, up is positive Z.
PIVOTS = {
    "body": (0.0, 0.0, 0.0),
    "head": (0.0, 0.0, 1.74),
    "main": (0.55, 0.0, 1.5),
    "off": (-0.55, 0.0, 1.5),
    "right": (0.25, 0.0, 0.83),
    "left": (-0.25, 0.0, 0.83),
    "mantle": (0.0, 0.22, 1.6),
    "grip": (0.7, -0.4, 1.0),
    "crest": (0, 0, 2.25),
}


@dataclass
class Sculpt:
    """Collect named rigid sections before binding them to a common skeleton."""

    points: list[Point] = field(default_factory=list)
    faces: list[tuple[int, ...]] = field(default_factory=list)
    pigments: list[str] = field(default_factory=list)
    joints: list[str] = field(default_factory=list)
    joint: str = "body"
    rounded_sides: int = 8
    smooth_faces: set[int] = field(default_factory=set)

    def profile(
        self,
        center: Point,
        levels: list[tuple[float, float, float]],
        color: Color,
        sides: int = 8,
        turn: float = 0.0,
        lean: tuple[float, float] = (0.0, 0.0),
    ) -> None:
        """Sweep elliptical sections along a leaning axis around the given pivot."""
        # Downward sweeps need the same outward winding for directional lighting.
        if levels[-1][0] < levels[0][0]:
            levels = list(reversed(levels))
        start = len(self.points)
        x, y, z = center
        for height, rx, ry in levels:
            for i in range(sides):
                a = turn + tau * (i + 0.5) / sides
                self.points.append(
                    (
                        x + lean[0] * height + cos(a) * rx,
                        y + lean[1] * height + sin(a) * ry,
                        z + height,
                    )
                )
                self.joints.append(self.joint)
        self.faces.append(tuple(reversed(range(start, start + sides))))
        for j in range(len(levels) - 1):
            for i in range(sides):
                a = start + sides * j + i
                b = start + sides * j + (i + 1) % sides
                self.faces.append((a, b, b + sides, a + sides))
        self.faces.append(tuple(range(len(self.points) - sides, len(self.points))))
        self.pigments.extend([color] * (len(self.faces) - len(self.pigments)))

    def orb(self, center: Point, radii: Point, color: Color, sides: int = 8) -> None:
        """Add a rounded gemstone or organic mass."""
        x, y, z = radii
        start = len(self.faces)
        if sides == 8 and self.rounded_sides > 8:
            sides = self.rounded_sides
        self.profile(
            center,
            [(z * sin(a), x * cos(a), y * cos(a)) for a in (-1.47, -0.87, -0.24, 0.39, 1.0, 1.47)],
            color,
            sides,
        )
        if sides > 8:
            self.smooth_faces.update(range(start, len(self.faces)))

    def taper(
        self,
        center: Point,
        height: float,
        base: float,
        top: float,
        color: Color,
        lean: tuple[float, float] = (0.0, 0.0),
        sides: int = 8,
        depth: float = 1.0,
    ) -> None:
        """Add a tapered prism with independently controllable depth."""
        self.profile(
            center, [(0.0, base, base * depth), (height, top, top * depth)], color, sides, lean=lean
        )

    def mesh(self, name: str) -> bpy.types.Object:
        """Build the Blender mesh with named materials and bone weights."""
        mesh = bpy.data.meshes.new(name)
        mesh.from_pydata(self.points, [], self.faces)
        mesh.update()
        obj = bpy.data.objects.new(name, mesh)
        bpy.context.collection.objects.link(obj)
        colors = list(dict.fromkeys(self.pigments))
        for color in colors:
            material = bpy.data.materials.get(color) or bpy.data.materials.new(color)
            rgb = bytes.fromhex("39baff" if color == TEAM else color)
            material.diffuse_color = (*(pow(c / 255, 2.2) for c in rgb), 1.0)
            mesh.materials.append(material)
        for polygon, color in zip(mesh.polygons, self.pigments, strict=True):
            polygon.material_index = colors.index(color)
            polygon.use_smooth = polygon.index in self.smooth_faces
        for joint in PIVOTS:
            indices = [i for i, bone in enumerate(self.joints) if bone == joint]
            if indices:
                obj.vertex_groups.new(name=joint).add(indices, 1.0, "REPLACE")
        return obj
