# Dawn Basin art

The Python files here are the editable sources for this original artwork. The renderer consumes the packaged exports in [assets](../python/moba_env/arena/assets). Playing, capturing and training require no Blender install. To rebuild with the tested Linux tools, run from the fork root using a separate Python 3.13 environment.

```sh
uv venv --python 3.13 runs/art-tools
uv pip install --python runs/art-tools/bin/python bpy==5.1.2 numpy==2.5.5 pillow==13.0.0
runs/art-tools/bin/python art/export.py
runs/art-tools/bin/python art/illustrate.py
PYTHONPATH=python/tools .venv/bin/python -c 'from gallery import inventory; print(sorted(inventory()))'
```

Open `runs/art/basin.blend` in Blender 5.1.2. The outliner hides all but the first model at their shared origin. Select one model and the Basin armature, then choose an action in the Action Editor. The scene covers frames 1–21. Rebuilding replaces this working file. Keep changes in the source scripts.

- [characters.py](characters.py) builds champions and waves. [geometry.py](geometry.py) builds creatures, fortifications, wards and scenery. Replace a silhouette there and preserve its catalog name. Keep the foot pivot at the origin, forward along −Y and up along +Z. One Blender unit scales to the model's reference size in game units, for example 78 for a champion. Hexadecimal materials specify RGB and TEAM requests the runtime team pigment.
- [sculpt.py](sculpt.py) defines the body, head, main hand, off hand, right leg, left leg, mantle, weapon grip and crest pivots. Each vertex follows one bone. [export.py](export.py) bakes 21 samples each of idle, walk, attack, cast, hurt, recall, death, stun, dash and spawn. Each champion also has named walk, attack and cast variations. Each minion type has its own attack, for 29 clips in all. The player samples phases using visible simulation facts.
- The player uses two compressed NumPy archives. Each model holds float32 triangle corners with position, normal, pigment and a joint index. Each clip holds float32 4 × 4 skinning transforms in pivot order. Direct upload avoids a general scene importer and GLB animation runtime for this fixed rigid rig. No pickle data is needed. The GPU shaders live beside these assets.
- [illustrate.py](illustrate.py) projects the meshes for portraits and paints the equipment and spell atlas. Update [spells.py](../python/moba_env/arena/spells.py) for a new spell motif. The shared style also drives previews and combat effects. The gallery checks required names, distinct art, nonstatic animation and recorded on-screen coverage. Inspect the [player gallery](../python/moba_env/arena/README.md#visual-evidence) before accepting changes.


The world uses a two-by-two subpixel grid, one depth buffer and a linear resolve before drawing screen-space effects and text. This keeps small silhouettes smooth and the HUD at native resolution. It requires a texture twice the display width and height. On the tested Mesa D3D12 driver, hardware multisampling gave different low bits on identical repeated draws. Keep the exact replay comparison when changing the render path.
