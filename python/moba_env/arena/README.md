# Player arena

From the fork root, use the pinned Python and Rust toolchains and uv 0.13.13. The play extra uses pygame-ce, NumPy and ModernGL with OpenGL 3.3 over EGL. Linux needs a working EGL driver. On Ubuntu a source build of glcontext needs a C++ compiler and the X11 and GL headers (`libx11-dev libegl-dev libgl-dev`). Mesa software rendering uses `libegl1 libgl1-mesa-dri`. The simulation and vector clients need no graphics package. See the [art guide](../../../art/README.md) to rebuild the packaged artwork.

```sh
uv sync --locked --extra play
.venv/bin/python -m moba_env.arena --seat 0 --record runs/human.jsonl
.venv/bin/python -m moba_env.arena --replay runs/human.jsonl --seat 7
```

For mid-lane practice run `.venv/bin/python -m moba_env.arena --lane --seat 2`. This activates only the opposing bot in your role. Waves and structures still operate across the whole map. Omit `--lane` to play against the nine bots.

Check the drawing device with `.venv/bin/python -c 'from moba_env.arena.world import context; print(context().info["GL_RENDERER"] )'`. On the tested NVIDIA WSL2 machine, default EGL selected llvmpipe. To select hardware there, set the following in the shell before starting Python.

```sh
export GALLIUM_DRIVER=d3d12 MESA_D3D12_DEFAULT_ADAPTER_NAME=NVIDIA
export LD_LIBRARY_PATH="/usr/lib/wsl/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
```

Record into a new file. Escape closes and seals a partial match. For a live spectator session use `--watch`. To produce and verify a full bot recording without opening a window, run the following.

```sh
.venv/bin/python -m moba_env.arena --simulate --record runs/arena-demo.jsonl
.venv/bin/python -m moba_env.arena --replay runs/arena-demo.jsonl --seat 2 --capture 1550
```

The second command reconstructs to the end and checks action results and the engine fingerprint. Open the paired PNG and JSON under `runs/inspection/`. F2 saves the same pair while playing or watching. On playback and while watching, use 0 through 9 for perspective and Space to pause. Each seat has its own recorded camera. The [2D spectator inspector](../../../replay/README.md) still reads the original scripted match format. Player recordings contain controls for all ten seats and must stay outside policy inputs.

## First game

Blue seats 0–4 are Gravel, Thorn, Vesper, Quill and Mender. Red seats 5–9 follow the same lineup. On seat 0 press Ctrl+E to learn Charge. Buy an item at the fountain, right-click up the top lane and aim E at an approaching enemy champion. The first enemy champion struck is airborne for 0.75 seconds. This interrupts dashes, recalls and unfinished windups and blocks movement, attacks and new spell casts. Orders can be replaced while airborne. The current order resumes on landing. Already released projectiles and spells continue, and hits use the ground circle throughout.

| Input | Effect |
| --- | --- |
| Right-click terrain or minimap | Walk there, continuing until arrival or a new order |
| Right-click an enemy | Chase and repeat basic attacks without automatic spells |
| A / S | Attack-move at cursor / stop without acquiring a new target |
| Q W E R / Ctrl + slot | Quick cast / spend a skill point. Hover the slot for targeting and mana |
| Shift + ability / right-click | Hold the ability to preview, release to cast, right-click to cancel |
| Tab / click allied portrait | Hold the visible scoreboard / move the camera to an ally |
| Click a skill / + / gold / consumable | Aim with a left-click or cast on self / learn / open shop / use or aim |
| D / F / B | Flash / Heal or Smite according to role / recall |
| P, left-click a shop tile, 1–6 in shop | Toggle shop, buy, sell an inventory slot |
| H / T / Y / G | Use potion / stealth ward / sentry ward / danger ping |
| Arrows, left-click minimap, Space, wheel | Pan, relocate camera, follow self, zoom |

Use `--width 1280 --height 720` to change resolution, `--seed` for the match and `--visual-seed` for materials, lights and decorations. Use `--seconds` to shorten the time cap. The default resolution is 960 × 540. The default cap is 40 minutes. A game can end earlier with core destruction.

Resize the window freely. The image keeps its aspect ratio, clicks in the margins are ignored, and recordings and F2 captures retain the configured resolution.

## Boundaries

```text
SDL events       LaneBot         external policy       recording
    └────────────────┴────────────────────┴────────────────┘
                        Input batches
                             ↓
           Match.step → Controls.apply → Engine.issue
                             ↓
                  Engine.advance(1) at 20 Hz
                             ↓
        Engine.observe + cues → Player + Camera → View
                                    ├─ structured sample
                                    ├─ Renderer + team sight → window or bytes
                                    └─ labels for training only
```

Start in [match.py](match.py). It samples before issuing, applies simultaneous batches in seat order, and owns simulation advancement. The driver receives a frozen player view and public map. The original scripted match controller is excluded from player matches. Use [baseline.py](baseline.py) for tactics, [controls.py](controls.py) for input mappings, and [camera.py](camera.py) for projection. The lane heuristic makes one decision every eight ticks. It uses simple fixed item purchases and sends the jungle role to mid. Its strength and team balance are uncalibrated.

For an ability, start with the champion in `crates/moba-core/src/champions/` and its values in `balance.rs`. Add reusable effect behavior in `effects.rs`. A new visible mechanic crosses the Rust binding through `wire/arena.rs` and the typed [view](view.py). No renderer code belongs in the simulation. [spells.py](spells.py) owns spell styles and [effects.py](effects.py) draws their cues. [layout.py](layout.py) owns HUD hit rectangles shared by input and labels. [world.py](world.py) draws the depth-tested scene. [animation.py](animation.py) selects poses from the visible tick. Extreme overlaps can produce visual occlusion artifacts. Fog is a smoothed 48 × 27 sample of engine sight. Unit visibility uses the exact engine rule before drawing.

## Observations

Call `sample(match, seat, Mode.PAIRED)` before `match.step({seat: events})`. An empty tuple means silence. Each input is a cursor pixel or a key/button transition. The display has a top-left origin and half-open bounds. Ground positions use game units from bottom left. The camera center and zoom determine both projection and picking. A scope change, key release, pan or empty tick can matter even if no engine command is issued.

The structured view includes self resources, team-visible units, public structures, kill scores, recent team pings and visible spell footprints. An anchor can be visible on the minimap while outside the camera. Unit identities are team-observed ids. A visual lift changes only the rendered body. RGB is packed unsigned bytes with shape (height, width, 3) and no spectator overlays. Appearance settings are recorded separately. Pixel equality is tested on the same renderer build and platform.

[observations.py](observations.py) keeps labels out of the actor input. Each target has an observed identity, ground anchor in pixels, health fraction in [0,1], optional bar center and masks. Masks describe projected anchor and HUD availability, not per-pixel segmentation. Cooldowns use seconds and named slots. Ignore unlearned or obscured slots. Preserve the match settings, seat and tick when storing samples. Playback yields the same mutable match at successive boundaries, so save the sample while iterating.

The game publishes motion (heading, aim, normalized attack wind-up, shield HP and action flags), effects and one second of recent cues. Each cue names its observed actor, action and first visible boundary. Positions use ground coordinates. A counterpart or destination is absent when unavailable. The same team-filtered data drives effects and labels. A click marker acknowledges input, a cross and message indicate rejection, a wind-up line shows a threat, and release, contact and damage cues describe separate outcomes. Old control recordings without presentation metadata play with the installed artwork. Preserve the exact build and driver for pixel comparisons.

`prepare(match, seat, mode)` freezes the tick before returning a callable. Invoke it on a persistent drawing thread to complete readback while the game advances. Window play offers three paint opportunities per tick with one frame in flight. It can drop a display frame. The clock never waits for GPU completion during play. Pose interpolation uses only the current action. Positions, hit tests and labels remain at the last simulation boundary. F2 saves the boundary view independently of fractional poses. Player samples always use boundary poses.

## Visual evidence

Run from the fork root with fresh output directories.

```sh
.venv/bin/python python/tools/gallery.py --record runs/evidence runs/basin-final
.venv/bin/python -m moba_env.arena --replay runs/evidence/duel.jsonl --seat 5 --capture 623 --output runs/duel
.venv/bin/python -m moba_env.arena --replay runs/evidence/match.jsonl --seat 2
.venv/bin/python python/tools/score_replay.py runs/evidence/match.jsonl
```

Open [the local gallery](../../../runs/basin-final/index.html) and hover a clip to play at 20 Hz. Each caption gives the recording, seat and starting tick. The JSON report checks the engine inventory and detected player evidence. The armory drill buys and sells all catalog items. The lineup shows both teams and their buildings at close range. Only `match` is a complete five-a-side bot game. The other recordings stage specific encounters through normal inputs. The map tour visits the same landmarks from both teams at three zooms. Omit `--record` and choose a new output directory to reuse recordings. The full gallery needs about 800 MiB.

The scoring check takes seat 2 at ticks 1300–1600 and carries previous labels forward as a deliberately simple prediction. It scores visible attack phases and casts, joins adjacent visible homing shots and impacts by observed source and victim, excludes ambiguous duplicates and measures health-fraction and cooldown errors with availability masks. These are alignment checks. The predictor uses previous labels, so its score says nothing about a vision model.

## Verify player behavior

From the fork root, use the play environment above. Run these checks when changing input, visibility, observations, rendering or playback.

```sh
.venv/bin/python -m pytest -q -rs python/tests/test_arena.py python/tests/test_visuals.py
.venv/bin/python python/tools/verify_arena.py
```

The tests drive the window with keyboard and mouse events, resize it, capture a frame and check movement and targeting. The default uses SDL's dummy driver. On X11, run `ARENA_TEST_DISPLAY=x11 .venv/bin/python -m pytest -q python/tests/test_arena.py::test_sdl_player_and_capture` for the real window check. Report which driver ran and any skips.

The [verification tool](../../tools/verify_arena.py) prints a fresh directory under `runs/`. It records an 80-second seed 1 bot match, saves two seconds of live mid-lane PNG and JSON pairs, checks each against paired policy observations and separate labels on playback, then verifies the terminal fingerprint. Retain the output from a failing run. Compare the same seat and ticks across revisions on the same renderer build and hardware when testing reproducibility.

Review the capture at gameplay size. Examine frames before, during and after a visible action. Check which target a viewer could identify, when the impact becomes visible and whether fog, overlapping bars or the HUD obscure it. The comparison detects disagreement between two paths. A defect shared by both needs a separate behavioral test or visual inspection. For changes outside this encounter, record the affected interaction using the player commands above.

## Full checks

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo test --locked --release --test full_game golden_full_match_hash -- --ignored
cargo build --locked --release -p moba-cli
.venv/bin/ruff check python art
.venv/bin/ruff format --check python art
.venv/bin/mypy
.venv/bin/python -m pytest -q python/tests replay/tests
```

The existing HTTP tests use loopback servers.
