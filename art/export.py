"""Build the editable Blender collection and bake rigid skinning for real-time use."""

from math import sin, tau
from pathlib import Path

import bpy
import numpy as np
from characters import CLOTH, adventurer
from geometry import BEASTS, STRUCTURES, beast, foliage, monument
from sculpt import PIVOTS, TEAM

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "python/moba_env/arena/assets"


def skeleton() -> bpy.types.Object:
    """Bind rigid pieces to named pivots in a single shared rest pose."""
    rig = bpy.data.objects.new("Basin", bpy.data.armatures.new("Basin"))
    bpy.context.collection.objects.link(rig)
    bpy.context.view_layer.objects.active = rig
    bpy.ops.object.mode_set(mode="EDIT")
    for name, p in PIVOTS.items():
        bone = rig.data.edit_bones.new(name)
        bone.head = p
        bone.tail = (p[0], p[1] + 0.3, p[2])
        if name != "body":
            bone.parent = rig.data.edit_bones[{"crest": "head", "grip": "main"}.get(name, "body")]
    bpy.ops.object.mode_set(mode="OBJECT")
    return rig


def minion_attack(pose: bpy.types.bpy_prop_collection, kind: str, phase: float) -> None:
    """Gather weight, extend toward contact at frame 12, then recover in place."""
    body = pose["body"]
    weapon = pose["main"]
    # Negative local Y faces the target. Keep the head trained on it through the turn.
    timing = [0, 0.34, 0.44, 0.55, 0.68, 1]
    extension = float(np.interp(phase, timing, [0, -0.32, -0.19, 0.52, 0.26, 0]))
    swing = float(np.interp(phase, timing, [0, -0.88, -0.65, 1, 0.62, 0]))
    body.location.y = -extension
    body.rotation_euler.x = 0.16 * swing
    body.rotation_euler.z = -0.32 * swing
    pose["head"].rotation_euler.z = -body.rotation_euler.z
    weapon.rotation_euler.x = -0.67 * swing
    pose["grip"].rotation_euler.x = 1.68 * swing
    if kind == "caster":
        body.location.z = 0.24 * max(0, -swing)
        pose["crest"].rotation_euler.z = 1.54 * swing
    elif kind == "siege":
        # A cannon kicks back after firing along its barrel.
        body.rotation_euler.z = 0
        body.location.y = np.interp(phase, timing, [0, 0, -0.09, -0.2, 0.44, 0])
    else:
        weapon.rotation_euler.z = -0.42 * swing
        pose["off"].rotation_euler.x = 0.4 * swing
        if kind == "super":
            weapon.rotation_euler.y = -0.58 * swing


def signature(
    pose: bpy.types.bpy_prop_collection, hero: str, action: str, arc: float, stride: float
) -> None:
    """Give each hero a gait, weapon stroke and casting silhouette on the common rig."""
    body = pose["body"]
    weapon = pose["main"]
    off = pose["off"]
    if action == "walk":
        if hero == "gravel":
            body.rotation_euler.y = 0.16 * stride
            body.location.z *= 0.45
        if hero == "thorn":
            body.rotation_euler.x = 0.29
            weapon.rotation_euler.x += 0.69
        if hero == "vesper":
            body.location.z = 0.16 + 0.12 * stride
            for leg in ("right", "left"):
                pose[leg].rotation_euler.x *= 0.27
        if hero == "quill":
            weapon.rotation_euler.y = 0.53
            off.rotation_euler.x = -0.67
        if hero == "mender":
            pose["mantle"].rotation_euler.x += 0.25
            body.rotation_euler.z = 0.21 * stride
        return
    if hero == "gravel":
        weapon.rotation_euler.y = 0.62 * arc
        body.rotation_euler.x = (0.45 if action == "attack" else -0.36) * arc
    if hero == "thorn":
        weapon.rotation_euler.z = 1.5 * stride
        off.rotation_euler.z = -1.1 * stride
        body.rotation_euler.x = 0.4 * arc
    if hero == "vesper":
        weapon.rotation_euler.y = -1.0 * arc
        body.location.z += 0.4 * arc
    if hero == "quill":
        body.rotation_euler.z = 0.84 * arc
        weapon.rotation_euler.x = -1.41 * arc
        off.location.y = 0.53 * stride
    if hero == "mender":
        weapon.rotation_euler.y = 1.3 * arc
        off.rotation_euler.y = -1.3 * arc
        pose["head"].rotation_euler.x = -0.35 * arc


MINIONS = ("melee", "caster", "siege", "super")


def animate(rig: bpy.types.Object) -> dict[str, np.ndarray]:
    """Key the rig and export four-by-four skinning matrices for each clip."""
    clips = {}
    actions = (
        "idle",
        "walk",
        "attack",
        "cast",
        "hurt",
        "recall",
        "death",
        "stun",
        "dash",
        "spawn",
    )
    sequences = [(name, "") for name in actions]
    sequences.extend(
        (name, hero)
        for hero in ("gravel", "thorn", "vesper", "quill", "mender")
        for name in ("walk", "attack", "cast")
    )
    sequences.extend(("attack", name) for name in MINIONS)
    for name, hero in sequences:
        clip = f"{hero}_{name}" if hero else name
        rig.animation_data_create()
        action = bpy.data.actions.new(clip)
        action.use_fake_user = True
        rig.animation_data.action = action
        frames = []
        for i in range(21):
            t = i / 20
            stride = sin(t * tau)
            arc = sin(t * tau / 2)
            bend = {"death": t, "spawn": 1 - t}.get(name, 0.0)
            pose = rig.pose.bones
            for bone in pose:
                bone.rotation_mode = "XYZ"
                bone.rotation_euler = (0.0, 0.0, 0.0)
                bone.location = (0.0, 0.0, 0.0)
            pose["body"].location.z = 0.034 * stride
            pose["head"].rotation_euler.z = 0.12 * stride
            pose["mantle"].rotation_euler.x = 0.09 * stride
            if name == "walk":
                pose["right"].rotation_euler.x = 0.69 * stride
                pose["left"].rotation_euler.x = -0.69 * stride
                pose["main"].rotation_euler.x = -0.39 * stride
                pose["off"].rotation_euler.x = 0.39 * stride
                pose["body"].location.z = 0.14 * abs(stride)
                pose["mantle"].rotation_euler.x = 0.31 + 0.08 * stride
            elif name == "attack":
                sweep = np.interp(t, [0, 0.38, 0.56, 0.7, 1], [0.0, 1.4, -1.12, -0.83, 0.0])
                pose["main"].rotation_euler.x = sweep
                pose["off"].rotation_euler.x = -0.53 * arc
                pose["body"].rotation_euler.z = 0.53 * sweep
                pose["body"].location.y = -0.32 * arc
            elif name == "cast":
                pose["main"].rotation_euler.x = -1.52 * arc
                pose["off"].rotation_euler.x = -1.52 * arc
                pose["body"].location.z = 0.28 * arc
            elif name == "hurt":
                pose["body"].rotation_euler.x = -0.24 * arc
            elif name == "recall":
                pose["body"].rotation_euler.z = t * tau
                pose["body"].location.z = 0.36 * arc
            elif name == "stun":
                pose["head"].rotation_euler.z = 0.51 * stride
                pose["body"].rotation_euler.y = 0.15 * stride
            elif name == "dash":
                pose["body"].rotation_euler.x = 0.43 * arc
                pose["mantle"].rotation_euler.x = 1.1 * arc
            elif bend:
                pose["body"].rotation_euler.x = -1.5 * bend
                pose["body"].location.z = 0.23 * bend
            pose["crest"].rotation_euler.x = 0.12 * stride
            if name == "walk":
                pose["body"].rotation_euler.z = 0.12 * stride
                pose["head"].rotation_euler.z = -0.12 * stride
                for leg, lift in (("left", stride), ("right", -stride)):
                    pose[leg].location.z = 0.17 * max(0.0, lift)
            elif name == "attack":
                pose["grip"].rotation_euler.x = -0.71 * stride
                pose["head"].rotation_euler.z = -0.31 * sweep
                pose["mantle"].rotation_euler.x = 0.48 * arc
            elif name == "hurt":
                pose["head"].rotation_euler.x = 0.38 * arc
                pose["body"].location.y = 0.24 * arc
            if hero in MINIONS:
                minion_attack(pose, hero, t)
            elif hero:
                signature(pose, hero, name, arc, stride)
            for bone in pose:
                bone.keyframe_insert("location", frame=i + 1)
                bone.keyframe_insert("rotation_euler", frame=i + 1)
            bpy.context.view_layer.update()
            frames.append(
                [
                    np.array(pose[j].matrix @ rig.data.bones[j].matrix_local.inverted())
                    for j in PIVOTS
                ]
            )
        clips[clip] = np.asarray(frames, dtype="f4")
    rig.animation_data.action = bpy.data.actions["idle"]
    return clips


def bake(obj: bpy.types.Object) -> np.ndarray:
    """Pack deindexed triangle corners as rest position, normal, pigment and bone."""
    mesh = obj.data
    mesh.calc_loop_triangles()
    rows = []
    for tri in mesh.loop_triangles:
        color = mesh.materials[tri.material_index].name
        rgb = [-1.0, 0.0, 0.0] if color == TEAM else [c / 255 for c in bytes.fromhex(color)]
        for idx in tri.vertices:
            vertex = mesh.vertices[idx]
            group = obj.vertex_groups[vertex.groups[0].group].name
            normal = vertex.normal if tri.use_smooth else tri.normal
            rows.append((*vertex.co, *normal, *rgb, list(PIVOTS).index(group)))
    return np.asarray(rows, dtype="f4")


def main() -> None:
    """Build original models, editable blend file and compact player archives."""
    bpy.ops.wm.read_factory_settings(use_empty=True)
    rig = skeleton()
    meshes = {}
    figures = {name: adventurer(name) for name in CLOTH}
    figures.update({name: beast(name) for name in BEASTS})
    figures.update({name: monument(name) for name in STRUCTURES})
    figures.update({name: foliage(name) for name in ("pine", "rock", "reeds")})
    for i, (name, model) in enumerate(figures.items()):
        obj = model.mesh(name)
        meshes[name] = bake(obj)
        if name in CLOTH or name in BEASTS:
            obj.modifiers.new("Rig", "ARMATURE").object = rig
            obj.parent = rig
        # The outliner selects a single model on the shared origin for editing.
        obj.hide_set(i != 0)
    clips = animate(rig)
    ASSETS.mkdir(exist_ok=True)
    np.savez_compressed(ASSETS / "figures.npz", **meshes)
    np.savez_compressed(ASSETS / "motion.npz", **clips)
    directory = ROOT / "runs/art"
    directory.mkdir(parents=True, exist_ok=True)
    bpy.context.scene.frame_end = 21
    bpy.context.scene.frame_set(1)
    bpy.ops.wm.save_as_mainfile(filepath=str(directory / "basin.blend"))
    print(len(meshes), "models and", len(clips), "clips")


if __name__ == "__main__":
    main()
