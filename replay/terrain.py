"""Extract the geometry of the engine's standard map."""

import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

from .interface import Point, Terrain


def points(node: ElementTree.Element) -> list[Point]:
    """Read coordinate pairs from a single SVG shape."""
    coordinates = []
    for pair in node.attrib["points"].split():
        horizontal, vertical = pair.split(",")
        coordinates.append((float(horizontal), float(vertical)))
    return coordinates


def terrain(binary: Path) -> Terrain:
    """Read lanes, walls and brush from the matching engine renderer."""
    with TemporaryDirectory() as directory:
        path = Path(directory) / "map.svg"
        subprocess.run([binary, "render-map", "--out", path], check=True)
        svg = ElementTree.parse(path).getroot()
    result = Terrain([], [], [])
    for node in svg:
        tag = node.tag.split("}")[-1]
        if tag == "polyline" and "stroke-dasharray" not in node.attrib:
            result.lanes.append(points(node))
        elif tag == "polygon":
            match node.attrib["fill"]:
                case "#23261f":
                    result.walls.append(points(node))
                case "#3f8a35":
                    result.brush.append(points(node))
    if (
        not (result.lanes and result.walls and result.brush)
        or svg.attrib["viewBox"] != "0 0 1200 1200"
    ):
        raise ValueError("Expected map version 1 with lanes, walls and brush in a 1200px view box")
    return result
