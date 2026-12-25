"""One offscreen depth buffer for window play, replay and training."""

from math import cos, sin
from pathlib import Path
from struct import Struct
from threading import local
from typing import cast

import moderngl as gl
import numpy as np
import pygame

from .animation import pose, remnants
from .camera import Camera, Display
from .fog import Fog
from .landscape import Basin, Prop
from .models import TEAMS
from .view import Entity, Map, View

ASSETS = Path(__file__).with_name("assets")
INSTANCE = Struct("8f")

_contexts = local()


def context() -> gl.Context:
    """Share one EGL context per drawing thread across matches."""
    if not hasattr(_contexts, "device"):
        _contexts.device = gl.create_standalone_context(backend="egl", require=330)  # type: ignore[arg-type]  # backend is a string in glcontext
    return cast(gl.Context, _contexts.device)


def program(device: gl.Context, name: str) -> gl.Program:
    """Compile the two stages of one material."""
    return device.program(
        vertex_shader=(ASSETS / f"{name}.vert").read_text(),
        fragment_shader=(ASSETS / f"{name}.frag").read_text(),
    )


def uniform(program: gl.Program, name: str) -> gl.Uniform:
    """Require a shader parameter rather than a vertex attribute."""
    parameter = program[name]
    if not isinstance(parameter, gl.Uniform):
        raise TypeError(f"Expected uniform {name}")
    return parameter


def placement(
    x: float, y: float, z: float, scale: float, yaw: float, team: str | None
) -> tuple[float, ...]:
    """Pack a world transform and team tint into one GPU instance."""
    r, g, b = TEAMS[team]
    return (x, y, z, scale, yaw, r / 255, g / 255, b / 255)


class Scenery:
    """Static map placements in authored order, shared by both passes."""

    def __init__(self, props: list[Prop]) -> None:
        """Pack the transforms once and keep double precision anchors for culling."""
        self.models: list[str] = [prop.model for prop in props]
        self.anchors: np.typing.NDArray[np.float64] = np.array(
            [(*prop.position, 0.0, 1.0) for prop in props]
        ).reshape(-1, 4)
        self.instances: np.typing.NDArray[np.float32] = np.array(
            [placement(*p.position, 0, p.scale, p.yaw, p.team) for p in props], dtype="f4"
        )

    def visible(self, camera: Camera) -> dict[str, bytes]:
        """Project all anchors together and retain the original first-visible model order."""
        width, height = camera.display.size
        projection = np.asarray(camera.projection()).reshape(4, 4)
        x, y, _, depth = projection @ self.anchors.T
        # Expand the clip volume for models with roots just beyond the screen.
        half_width, half_height = width / 2, height / 2
        visible = (
            (np.abs(x) < (1 + 100 / half_width) * depth)
            & (y > -(1 + 80 / half_height) * depth)
            & (y < (1 + 180 / half_height) * depth)
        )
        batches: dict[str, list[int]] = {}
        for index in np.flatnonzero(visible).tolist():
            batches.setdefault(self.models[index], []).append(index)
        return {name: self.instances[indices].tobytes() for name, indices in batches.items()}


class World:
    def __init__(self, terrain: Map, display: Display, seed: int) -> None:
        """Load the compiled Blender assets once for this player's render target."""
        self.device = context()
        self.fraction = 0.0
        # Shade a regular 2x2 subpixel grid and resolve it in one linear sample.
        size = (display.width * 2, display.height * 2)
        self.color = self.device.texture(size, 4)
        self.target = self.device.framebuffer([self.color], self.device.depth_renderbuffer(size))
        self.shadow_mask = self.device.texture(size, 1)
        self.shadow_mask.repeat_x = self.shadow_mask.repeat_y = False
        self.shadow_target = self.device.framebuffer([self.shadow_mask])
        self.resolved = self.device.simple_framebuffer(display.size, components=4)
        self.reduce = self.device.vertex_array(program(self.device, "resolve"), [])
        self.ground = program(self.device, "ground")
        self.figure = program(self.device, "world")
        uniform(self.ground, "extent").value = terrain.size
        uniform(self.ground, "atlas").value = 0
        uniform(self.ground, "textureDetail").value = 2
        uniform(self.ground, "shadows").value = 3
        uniform(self.ground, "light").value = 1.0 + 0.065 * sin(seed)
        uniform(self.figure, "sun").value = (-0.55 + 0.24 * cos(seed), 0.33, 0.79)
        for stage in (self.ground, self.figure):
            uniform(stage, "sight").value = 1
        self.quad = self.device.vertex_array(self.ground, [])
        basin = Basin(terrain, seed)
        self.scenery = Scenery(basin.props)
        self.atlas = self.device.texture(
            basin.surface.get_size(), 3, memoryview(basin.surface.get_view("1"))
        )
        self.atlas.repeat_x = self.atlas.repeat_y = False
        self.atlas.build_mipmaps()
        self.sight: gl.Texture | None = None
        noise = np.random.default_rng(seed).integers(0, 256, (512, 512, 2), dtype=np.uint8)
        self.grain = self.device.texture((512, 512), 2, noise.tobytes())
        self.grain.build_mipmaps()
        self.instances = self.device.buffer(reserve=INSTANCE.size, dynamic=True)
        self.geometry: dict[str, gl.VertexArray] = {}
        with np.load(ASSETS / "figures.npz") as meshes:
            for name in meshes.files:
                mesh = meshes[name]
                if mesh.shape[1:] != (10,) or len(mesh) % 3 or not np.isfinite(mesh).all():
                    raise ValueError(f"Invalid triangle data for {name}")
                self.geometry[name] = self.device.vertex_array(
                    self.figure,
                    [
                        (
                            self.device.buffer(mesh),
                            "3f 3f 3f 1f",
                            "vertex",
                            "normal",
                            "pigment",
                            "joint",
                        ),
                        (self.instances, "4f 4f /i", "placement", "appearance"),
                    ],
                )
        with np.load(ASSETS / "motion.npz") as archive:
            self.clips = {k: archive[k].transpose(0, 1, 3, 2).copy() for k in archive.files}
        self.rest = np.tile(np.eye(4, dtype="f4"), (self.clips["idle"].shape[1], 1, 1))

    def apply_fog(self, fog: Fog) -> None:
        """Share one map-aligned texture across ground and foliage, resizing on zoom."""
        if self.sight is None or self.sight.size != fog.size:
            if self.sight is not None:
                self.sight.release()
            self.sight = self.device.texture(fog.size, 1)
            self.sight.repeat_x = self.sight.repeat_y = False
        self.sight.write(fog.texture())
        self.sight.use(1)
        for stage in (self.ground, self.figure):
            uniform(stage, "fogTransform").value = fog.transform()

    def draw(
        self, view: View, fog: Fog, units: list[Entity], hover: Entity | None
    ) -> pygame.Surface:
        """Project visible shadows, shade the ground once, then depth-test the models."""
        projection = np.array(view.camera.projection(), dtype="f4").reshape(4, 4).T.tobytes()
        for stage in (self.ground, self.figure):
            uniform(stage, "projection").write(projection)
        scenery = self.scenery.visible(view.camera)
        bodies = [*units, *self.edge_structures(view), *remnants(view)]
        self.apply_fog(fog)
        self.begin_shadows()
        self.draw_models(view, scenery, bodies, None)
        self.draw_ground(view)
        self.draw_models(view, scenery, bodies, hover)
        return self.resolve()

    def begin_shadows(self) -> None:
        """Keep the strongest occlusion at each ground sample, independent of triangle order."""
        self.shadow_target.use()
        self.shadow_target.clear()
        self.device.enable_only(gl.BLEND)
        self.device.blend_equation = (gl.MAX, gl.MAX)
        uniform(self.figure, "shadow").value = True

    def draw_ground(self, view: View) -> None:
        """Apply the current frame's shadows to the terrain and restore solid rendering."""
        self.target.use()
        self.target.clear(0.039, 0.086, 0.129, 1.0)
        self.device.enable_only(gl.DEPTH_TEST)
        self.device.blend_equation = (gl.FUNC_ADD, gl.FUNC_ADD)
        uniform(self.figure, "shadow").value = False
        self.atlas.use(0)
        self.grain.use(2)
        self.shadow_mask.use(3)
        uniform(self.ground, "time").value = (view.player.tick + self.fraction) / 20
        self.quad.render(mode=gl.TRIANGLE_STRIP, vertices=4)

    def upload_instances(self, data: bytes) -> None:
        """Let the driver retire the previous storage once queued draws have finished."""
        self.instances.orphan(len(data))
        self.instances.write(data)

    def draw_models(
        self, view: View, scenery: dict[str, bytes], bodies: list[Entity], hover: Entity | None
    ) -> None:
        """Draw the map props and posed models into the active render target."""
        uniform(self.figure, "bones").write(self.rest)
        uniform(self.figure, "scenery").value = True
        uniform(self.figure, "inBrush").value = False
        uniform(self.figure, "outline").value = 0.0
        for name, batch in scenery.items():
            self.upload_instances(batch)
            self.geometry[name].render(instances=len(batch) // INSTANCE.size)
        uniform(self.figure, "scenery").value = False
        for unit in bodies:
            self.unit(view, unit, hover == unit)

    def resolve(self) -> pygame.Surface:
        """Wrap the native four-channel readback without converting or copying pixels."""
        self.resolved.use()
        self.device.enable_only(0)
        self.color.use(0)
        self.reduce.render(mode=gl.TRIANGLE_STRIP, vertices=4)
        data = self.resolved.read(components=4)
        return pygame.image.frombuffer(data, self.resolved.size, "RGBX")

    def edge_structures(self, view: View) -> list[Entity]:
        """Include tall public buildings whose feet are just beyond the viewport."""
        edges = []
        # A structure can still protrude into the frame when its anchor is below it.
        width, height = view.camera.display.size
        for unit in view.player.entities:
            if unit.kind in ("tower", "core_tower", "core", "barracks"):
                x, y = view.camera.project(unit.position)
                margin = unit.size * view.camera.scale(unit.position[1]) * 2
                if (
                    -margin < x < width + margin
                    and -margin < y < height + margin * 2
                    and not view.camera.display.contains((x, y))
                ):
                    edges.append(unit)
        return edges

    def unit(self, view: View, unit: Entity, highlight: bool) -> None:
        """Draw a mesh and a silhouette rim around a hovered target."""
        action = pose(view, unit, self.fraction)
        transform = placement(*unit.position, unit.lift, unit.size, action.yaw, unit.team)
        self.upload_instances(INSTANCE.pack(*transform))
        mesh = self.geometry[unit.name]
        matrix = self.rest
        if action.clip != "rest":
            name = (
                f"{unit.name}_{action.clip}"
                if f"{unit.name}_{action.clip}" in self.clips
                else action.clip
            )
            clip = self.clips[name]
            frame = min(1.0, action.phase) * (len(clip) - 1)
            index = int(frame)
            matrix = clip[index]
            if frame > index:
                matrix = matrix + (clip[index + 1] - matrix) * (frame - index)
        uniform(self.figure, "bones").write(matrix)
        uniform(self.figure, "inBrush").value = (
            unit.kind == "champion" and unit.motion is not None and unit.motion.in_brush
        )
        if highlight:
            uniform(self.figure, "edge").value = (
                (0.32, 1.0, 0.91) if unit.team == view.player.team else (1.0, 0.22, 0.28)
            )
            uniform(self.figure, "outline").value = 0.075
            self.device.enable(gl.CULL_FACE)
            # The top-down RGB readback projection reverses screen winding.
            self.device.cull_face = "back"
            mesh.render()
            self.device.disable(gl.CULL_FACE)
        uniform(self.figure, "outline").value = 0.0
        mesh.render()
