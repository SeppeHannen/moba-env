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

Start the game or the training process from that shell. On this setup the device check should report D3D12 and the GPU name. Check this before comparing frame times. Use the same display size, seed and driver for pixel comparisons.

Record into a new file. Escape closes an open shop. Otherwise it exits and seals a partial match. For a live spectator session use `--watch`. To produce and verify a full bot recording without opening a window, run the following.

```sh
.venv/bin/python -m moba_env.arena --simulate --record runs/arena-v15.jsonl
.venv/bin/python -m moba_env.arena --replay runs/arena-v15.jsonl --seat 2 --capture 1550
```

The second command reconstructs to the end and checks action results and the engine fingerprint. Open the paired PNG and JSON under `runs/inspection/`. F2 saves the same pair while playing or watching. On playback and while watching, use 0 through 9 for perspective and Space to pause. Each seat has its own recorded camera. The [2D spectator inspector](../../../replay/README.md) still reads the original scripted match format. Player recordings contain controls for all ten seats and must stay outside policy inputs.

For a larger render target add `--width 1280 --height 720` to a new arena or farming run. Resizing the window only scales the current view. The recording fixes the original resolution for playback.

## Ten-wave farming

Choose a champion, team, lane and seed. The first command opens a game and automatically records a fresh attempt. Use the other commands for a headless baseline, an independent review, playback and an aligned frame. Use a fresh filename for each new recording.

```sh
.venv/bin/python -m moba_env.arena.farming --champion vesper --team blue --lane mid --seed 1
.venv/bin/python -m moba_env.arena.farming --champion quill --team blue --lane mid --seed 1 --simulate --record runs/quill.jsonl
.venv/bin/python -m moba_env.arena.farming --review runs/quill.jsonl
.venv/bin/python -m moba_env.arena --replay runs/quill.jsonl --seat 3
.venv/bin/python -m moba_env.arena --replay runs/quill.jsonl --seat 3 --capture 1279 --output runs/inspection
```

Screen-controlled games share the wave timing in [Balance::player_match](../../../crates/moba-core/src/balance.rs). In steady combat melee minions attack every 22 ticks, casters and siege minions every 40, and supers every 30. A caster or siege shot travels 62.5 ground units per tick. The quarter-cycle windup scales with the attack period. The same rules apply to both teams and all screen controllers, including the headless baseline. The strategic command benchmark uses its original balance.

[Death grace](../../../crates/moba-core/src/combat/death_grace.rs) applies on both teams in player matches and drills. A minion below 0.35% of maximum HP at the start of a lethal combat batch stays at 1 HP for one more tick (50 ms) if all incoming hits are minion basic attacks of at most 190 damage each after mitigation. A mixed batch resolves normally, so a champion already hitting alongside the minions keeps priority. The next tick allows one final contact, including a spell or projectile already on its way. Otherwise the minion dies at the end of that tick without a champion award. The window cannot renew. The normal health strip remains the only health display on the unit.

The drill records HP removed by the original hits before the 1 HP reset. The final death and reward use the actual settlement tick. In the [Quill deadline test](../../tests/test_farming.py), three minions strike at tick 2721. A Volley started at tick 2716 lands at 2722 for 26 gold. Starting at 2717 misses the deadline.

The exercise starts at tick zero with one controlled seat and nine idle champions at home. Waves spawn in all lanes at seconds 45, 75, …, 315. The selected lane defines the score. The CLI ends on core destruction, after 420 seconds (105 seconds after wave ten), or on exit. Escape seals a partial recording. Only spawned units count. Survivors remain unresolved. Other lanes, towers, purchases, passive gold, leveling and combat run normally. You can leave the lane, die or return to base. The engine's time-cap winner is irrelevant to this exercise.

To plug in a controller, create `Match(Settings(seed=1, seconds=DRILL_SECONDS, drill=Drill(2, "mid")))` from [match.py](match.py). Read `sample(game, 2, Mode.PIXELS)`, then call `game.step({2: events})` with physical inputs. Use [recording.py](recording.py) to record the returned steps and finish at the final boundary. Set `--width 1280 --height 720` and `--visual-seed 2` to change the view on a new run.

### Read the score

[Scoring](scoring.py) verifies the inputs, resolved actions and fingerprint before returning a report. Review writes a `.score.json` sidecar. The privileged timeline from `practice.rs` and `wire/practice.rs` is for evaluation only. Never feed these files or callbacks to an actor.

- Each enemy minion belongs to one wave from spawn through death. An opportunity means at least one decision boundary with the actor alive, target anchor on screen, target visible and within edge-to-edge basic range. This counts distinct units, regardless of HP, windup and cooldown. A spell can secure a kill outside that set. There is no estimate of what the player should have killed.
- Unattended counts lost deaths with no such window. Unattacked counts losses with a window but no basic windup and no player hit. A missed ground spell cannot reveal its intended victim. Survivors, kills and losses are distinct. An early exit can leave attacks unresolved.
- Secured and gold come from engine credit, including spell kills. Engine CS covers all lanes. Total CS/min uses elapsed time from tick zero. Each row assigns kills by wave membership and divides by minutes in that wave's accounting period. Periods start at the transition spawning each wave and run to the next spawn. Wave one includes the initial walk and the last row includes the tail until exit. Passive income uses the same disjoint periods. Row rates describe throughput per cohort, independent of death times. Starting gold and purchases are excluded.
- `commands` preserves the input tick, event index within the seat batch, pixel, action, observed pick, rejection and scoring identity when known. A repeated click on the same standing attack leaves it active. Each windup links back to its initiating order. Release, impact, death and end ticks name the resulting boundary. An attack can be nonlethal, canceled, overtaken by death during preparation or flight, or part of a lethal batch. Shared contact means another unit received the award. The report keeps every simultaneous hit and actual HP removed. Direct spell hits also carry slot, release and the accepted cast. An empowered basic remains a basic. An area aim has no invented unit pick.

Reproduce the reference case with the following commands. At tick 1345 Volley removes the last 252 and 192 HP from two minions for 26 gold each. At tick 3344 Quill contributes 75 of the 99.48 HP lost by one target. Inspect the cancellation at 1284, lost shot at 3488 and tower kill at 5757. The kiting sample moves immediately after three releases.

```sh
.venv/bin/python python/tools/farming_case.py runs/case.jsonl
.venv/bin/python -m moba_env.arena.farming --review runs/case.jsonl
.venv/bin/python python/tools/farming_case.py --kite runs/kite.jsonl
.venv/bin/python -m moba_env.arena --replay runs/kite.jsonl --seat 3
```

## First game

Blue seats 0–4 are Gravel, Thorn, Vesper, Quill and Mender. Red seats 5–9 follow the same lineup. On seat 0 press Ctrl+E to learn Charge. Buy an item at the fountain, right-click up the top lane and aim E at an approaching enemy champion. The first enemy champion struck is airborne for 0.75 seconds. This interrupts dashes, recalls and unfinished windups and blocks movement, attacks and new spell casts. Orders can be replaced while airborne. The current order resumes on landing. Already released projectiles and spells continue, and hits use the ground circle throughout.

Walking in player matches uses the [ground hitboxes](../../../crates/moba-core/src/walking.rs) of living structures and team-visible champions. A click beyond a blocker keeps the destination and steers around it. A click inside one approaches its edge. A fully blocked champion can wait for an opening. Each tick checks the whole step in stable champion order and stops at the next terrain waypoint if reached. Destroyed buildings, minions and hidden enemies do not block champions. Blink, Flash and dashes retain their own movement rules. A champion landing inside a body can walk out. The scripted benchmark keeps its previous movement rules.

| Input | Effect |
| --- | --- |
| Right-click terrain or minimap | Walk there, continuing until arrival or a new order |
| Right-click an enemy or its health bar | Chase and repeat basic attacks without automatic spells |
| Hold backtick (&#96;) | Target champions only with direct clicks and compatible targeted spells. A gold ring marks the cursor. Release to target other units again |
| Left-click a unit / empty ground | Inspect the target in the top left / clear selection |
| A / S | Attack-move at cursor / stop without acquiring a new target |
| Q W E R / Ctrl + slot | Quick cast / spend a skill point. Hover the slot or its + to compare ranks. Hold Shift for full details |
| Shift + ability / right-click | Hold the ability to preview, release to cast, right-click to cancel |
| Tab / click allied portrait | Hold the visible scoreboard / move the camera to an ally |
| Click a skill / + / gold / consumable | Aim with a left-click or cast on self / learn / open shop / use or aim |
| D / F / B | Flash / Heal or Smite according to role / recall |
| P / click gold | Toggle shop / open shop |
| Shop left-click / right-click | Inspect the build path / buy a tile or sell an inventory slot |
| 1–6 | Use a consumable in play or sell from that slot while shopping |
| H / T / Y / G | Use potion / stealth ward / sentry ward / danger ping |
| Edge or corner / arrows | Pan continuously while the pointer stays at the rim or keys stay down |
| Left-click minimap / Space / wheel | Relocate camera / follow self / zoom |

Use `--width 1280 --height 720` to change resolution, `--seed` for the match and `--visual-seed` for materials, lights and decorations. Use `--seconds` to shorten the time cap. The default resolution is 960 × 540. The default cap is 40 minutes. A game can end earlier with core destruction.

Resize the window freely. The image keeps its aspect ratio. Moving into the margins continues edge scrolling. Clicks in the margins are ignored. Leaving the window stops pointer scrolling. Recordings and F2 captures retain the configured resolution. Use at least 960 × 540 to read the small labels.

### Try a build

Open **P**, click **Attack damage** and **Attack speed**, then left-click **Stormbow**. The four results give both stats. Add **Health** to narrow the results to Blood Banner. Click a filter again to remove it, or use **Clear filters**. **Recommended** shows a fixed shortlist for the seat's role. Filters also apply to this list.

Right-click **Iron Blade** in the Stormbow tree. The 400 G component stays in your inventory and the price of Stormbow drops from 2,800 G to 2,400 G. Select the blade to follow its upgrade links back up. Use **Purchase** or right-click the result when you have enough gold. The game consumes complete components first and individual ingredients for missing components, using each copy once. Combining works with a full inventory if it makes room. You can browse anywhere and trade in your own fountain or while dead. Selling refunds 70% of full price. Each inventory slot shows one equipment item or consumable stack.

### Read a spell

The blue number on each Q/W/E/R icon is its mana cost, even during cooldown. Hover the icon or its **+** for the current calculation. Hold **Shift** on hover for the full catalog text. Read across a row to compare all ranks at your current stats. The gold column marks the learned rank. Required level is the minimum champion level for each rank. A **+** appears only if you have a point and can spend it there. Unlearned spells preview rank one. Maxed spells have no next rank.

Try Vesper in seat 2. Learn Q and buy Apprentice Tome at the fountain. The 25 AP changes Arc Bolt from 190 to **190 + 0.18 × 25 = 194.5** magic damage. At the same AP, rank two gives 279.5, changes cooldown from 6 to 5.5 seconds and costs 55 instead of 50 mana.

Amounts are raw per target before defenses, shields and remaining health. They use your effective stats at the observed tick. A cast uses its committed rank and the stats at release. Multi-pulse spells show the total and one pulse. Hunt lists its missing-health coefficient separately because contact determines the bonus. Shatter Strike shows only the bonus on the next basic attack.

### Read a fight

Left-click a champion to pin current equipment, health, mana and visible conditions. Hover equipment for stats or the panel for the effects list. Death, loss of team vision or an empty scene click clears selection. Tab shows visible inventory on both teams. The upper right shows team kills, your kills / deaths / assists, minion kills and game time. The purple strip under your portrait tracks experience.

Floating combat numbers show only the watched player’s hits and awards. Large amber digits show HP you personally removed after mitigation, shields and the remaining HP limit. Blue brackets show your damage absorbed by shields. A short amber bar trails total health loss, including damage from minions and other players. A separate +G marks a visible last hit. Your hit and reward take priority when space is tight. Dense fights can still obscure individual contacts. No number predicts a future impact.

Champions turn translucent when their ground position enters brush. The ring and health bar stay solid. The shading describes the terrain underfoot. An enemy with vision inside the brush can still see you.

Minions pull back and swing or cast toward their target. A brief crescent on the struck side marks melee contact. Ranged shots travel from the attacker to the impact point. Basic attacks have no connecting lines or flight target rings. The marker after your own click and the spell preview remain separate.

Each [health bar](nameplates.py) stays above its unit, centered horizontally on the ground hitbox. Height follows the model during a knock-up. At 960 × 540 a minion strip measures 36 × 4 pixels. The height scales with resolution with a four-pixel minimum. Every health strip draws above names, status text, shields and timers. Champion names use outlined text. A crossing strip hides the name and leaves the level in place if it fits. When health strips cross, the order from front to back is your champion, enemy champions, enemy minions, allied minions, allied champions and other units. Within each group, nearer units draw over distant ones. Bars can still overlap or clip at the screen edge. Hover changes the cursor and outlines the model. The bar keeps its actual fill, damage trail and windup indicators.

Right-click a target to start attacking. The gold line under the health bar grows during the windup. Moving before release cancels the attack. Move after release to kite while the projectile travels and the next attack recharges. A fresh click cannot shorten recovery. The windup scales with attack speed. Where eligible health strips overlap, the frontmost one takes priority. Where a strip crosses a body, the closer of the strip center and the body axis wins. Direct hits take priority over name text and the padded silhouette. Champion selection runs from the feet through the projected head. The width uses the camera scale at shoulder height. A wider margin helps with moving champions at high zoom. Extended weapons can reach outside this area. Collision and ranges stay on the ground.

When a champion and minion overlap, hold backtick and right-click the champion. If there is no champion under the pointer, a right-click walks to that spot. The modifier also works for inspection. It leaves ground spells, attack-move and Smite unchanged. Champion-only spells always ignore minions, even without the key. Hover previews and casts filter the same targets. The engine still checks range, visibility and cooldowns.

In arena play, Bramble and Hamstring prepare for 0.15 s. Arc Bolt, Bind, Volley and Gravity Well take 0.25 s. Landslide and Sanctuary take 0.35 s. Starfall and Longshot take 0.5 s. Other abilities are instant. The cast bar shows the remaining time. Preparation interrupts an unfinished basic attack. A movement or attack order waits until release. Another ability, Flash and recall are blocked during preparation. Death, stun or knock-up interrupts the cast. Mana and cooldown commit on acceptance. The separate scripted controller keeps its immediate spell rules.

Enemy waves continue past the last spawn point to the core. The core stays protected until both core towers fall. Normal targeting priorities, sight and attack range still apply.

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

Start in [match.py](match.py). It samples before issuing, applies simultaneous batches in seat order, and owns simulation advancement. The driver receives a frozen player view and public map. The original scripted match controller is excluded from player matches. Use [baseline.py](baseline.py) for tactics, [controls.py](controls.py) for input mappings, and [camera.py](camera.py) for projection. [Formation](../../../crates/moba-core/src/minions/formation.rs) assigns mirrored files and rear ranks. Minions alone give way to other minions. They resolve nearby intended positions simultaneously with a speed-limited step, holding their ground during windup and immobilization. Existing unit radii still govern attacks and collisions. A champion can pass through a wave. Temporary contact is possible in a bottleneck. All projections, sight, picks and labels use the resulting ground position.

The lane heuristic makes one decision every eight ticks. It budgets toward role-specific upgrades and sends the jungle role to mid. Its strength and team balance are uncalibrated.

The engine owns prices, item modifiers and recipes in `crates/moba-core/src/items.rs` and `balance.rs`. [shop.py](shop.py) computes the same visible tiles for input and [shop_render.py](shop_render.py). Filters come from positive engine modifiers. A policy can read `view.shop.filters`, `view.player.prices` and `view.player.can_trade`. To inspect tile bounds, construct `Shop(view.camera.display, terrain, view.player, view.shop)`. Send ordinary cursor and button events to interact. A pixel policy can use the rendered layout alone.

For an ability, start with the champion in `crates/moba-core/src/champions/` and its values in `balance.rs`. Add reusable effect behavior in `effects.rs`. A new visible mechanic crosses the Rust binding through `wire/arena.rs` and the typed [view](view.py). No renderer code belongs in the simulation. [spells.py](spells.py) owns spell styles and [effects.py](effects.py) draws their cues. [layout.py](layout.py) owns HUD hit rectangles shared by input and labels. [world.py](world.py) draws the depth-tested scene. [animation.py](animation.py) selects poses from the visible tick. Extreme overlaps can produce visual occlusion artifacts.

[Terrain fog](fog.py) samples team sight on a fixed map grid every 64 ground units. The camera selects a padded patch of that grid. Ground and scenery share the same softened shading. Each frame depends only on the current tick, so switching seats, skipping frames or seeking in a replay cannot carry sight forward. The engine still filters units and effects using exact team vision before drawing.

The [renderer](world.py) projects the current visible models and scenery into a fresh shadow mask each frame. Overlapping triangles keep the strongest shadow at each sample. The ground receives one softened shadow, so camera motion cannot change how many times a patch gets darkened. Moving limbs and airborne poses still change the silhouette.

Static scenery is packed once per map and culled in camera space. Both drawing passes use the same visible batches in their original order. Fog uploads precede drawing, and each instance upload replaces the buffer storage so the GPU can finish earlier draws independently. The renderer wraps the four-channel readback as an RGBX surface until the HUD is complete. Observations still own their packed RGB bytes. No previous frames or seat-specific visibility are reused.

## Observations

Call `sample(match, seat, Mode.PAIRED)` before `match.step({seat: events})`. An empty tuple means silence. Each input is a cursor pixel or a key/button transition. The display has a top-left origin and half-open bounds. Ground positions use game units from bottom left. The camera center and zoom determine both projection and picking. A scope change, key release, pan or empty tick can matter even if no engine command is issued.

The structured view includes self resources, team-visible units, public structures, kill scores, recent team pings and visible spell footprints. An anchor can be visible on the minimap while outside the camera. Unit identities are team-observed ids. A visual lift changes only the rendered body. RGB is packed unsigned bytes with shape (height, width, 3) and no spectator overlays. Appearance settings are recorded separately. Pixel equality is tested on the same renderer build and platform.

Each player ability carries its current `amount`, `mana`, hasted cooldown `duration` in seconds and secondary `bonuses`. The timer `cooldown` is the remaining time. `progression` holds the same terms with an explicit rank number for every rank. Each amount uses the same snapshot of caster stats. The tooltip rounds to two decimal places. The underlying player data retains engine precision. `next_rank` holds the same terms for the next rank of a learned, non-maxed ability. `player.can_upgrade(ability)` is the button state. `player.summoners` exposes D and F. A spell with no primary damage, heal or shield has a null amount. See [the formula definitions](../../../crates/moba-core/src/abilities/amount.rs) and [tooltip formatting](tooltips.py).

[observations.py](observations.py) keeps labels out of the actor input. Each target has an observed identity, ground anchor in pixels, health fraction in [0,1], optional bar center and masks. The health mask excludes strips cut by screen edges, HUD panels, the ability tooltip or another health strip drawn on top. A name or cast bar behind the strip leaves its health label available. A masked bar can still have a projected center. These masks approximate coverage using rectangles. Cooldowns use seconds and named slots. Ignore unlearned or obscured slots. Preserve the match settings, seat and tick when storing samples. Playback yields the same mutable match at successive boundaries, so save the sample while iterating.

Each visible projectile or zone carries an optional `spell` name. The binding publishes the actual originating ability only while the owner is visible. A basic attack or unobserved source has no spell label. An unseen target supplies no homing direction. The renderer uses the same view to choose the projectile silhouette, spell tint and team border.

The game publishes motion (heading, aim, boolean `in_brush`, normalized attack wind-up, shield HP and action flags), effects and one second of recent cues. Each cue names its observed actor, action and first visible boundary. Positions use ground coordinates. A counterpart or destination is absent when unavailable. The same team-filtered data drives effects and labels. A click marker acknowledges input, a cross and message indicate rejection, and release, contact and damage cues describe separate outcomes. The visible cast bar carries the spell name, duration and remaining time in ticks. Each champion's six equipment slots contain an identifier and stack count or null. For personal damage and shield absorption, actor is the victim and counterpart is the attacking champion. For a last hit, actor is the champion and counterpart is the victim. The recorded result preserves the pressed pixel and public target after picking.

Version 15 stabilizes projected shadows. Replay version 14 with the locked install at `bd5bbe2`.

Version 14 anchors fog to the map and softens its edges. Replay version 13 with the locked install at `3d5747a`.

Version 13 puts minion health above teammates’ health and enemy minions above allied minions for rendering, picking and training masks. Replay version 12 with the locked install at `bce2958`.

Version 12 changes the minion strip height used by drawing and picking, and the health mask follows the new drawing order. Replay version 11 with the locked install at `5a247c9`. Version 11 adds minion death grace. Replay version 10 with the locked install at `e49b1d2`. Version 10 changes the motion fields and rendered frames. Replay version 9 with the locked install at `97256e1`. Version 9 anchors health bars to hitboxes and changes how overlapping targets are picked. Replay version 8 with the locked install at `7718417`. Version 8 changes champion walking. Replay version 7 with the locked install at `4bc8b01`. Version 7 changes bar placement and which eligible unit receives a click on the visible health strip. Open version 6 recordings with the locked install at `ba185b9`. Version 6 ignores clicks on unavailable upgrade buttons and changes the rendered HUD. Use the fork at `e5b213a` with its locked install for version 5 recordings. Version 5 changes how the same pixel can resolve to a target. Use the fork at `2a93d61` for version 4 recordings. For a version 3 recording use the fork at `4acb931` with its matching locked install. To replay version 2 recordings use a separate checkout at `4c24e89` and run the same locked install there. Use the fork at `f0dd683` with its matching build to replay version 1 recordings. Preserve the exact build and driver for pixel comparisons.

`prepare(match, seat, mode)` freezes the tick before returning a callable. Invoke it on a persistent drawing thread to complete readback while the game advances. Window play offers three paint opportunities per tick with one frame in flight. It can drop a display frame. The clock never waits for GPU completion during play. Pose interpolation uses only the current action. Positions, hit tests and labels remain at the last simulation boundary. F2 saves the boundary view independently of fractional poses. Player samples always use boundary poses.

## Visual evidence

Run from the fork root with fresh output directories.

```sh
.venv/bin/python python/tools/gallery.py --record runs/review-recordings runs/review-gallery
.venv/bin/python -m moba_env.arena --replay runs/review-recordings/duel.jsonl --seat 5 --capture 623 --output runs/duel
.venv/bin/python -m moba_env.arena --replay runs/review-recordings/match.jsonl --seat 2
.venv/bin/python python/tools/score_replay.py runs/review-recordings/match.jsonl
```

Open [the local gallery](../../../runs/review-gallery/index.html) and hover a clip to play at 20 Hz. Each caption gives the recording, seat and starting tick. The JSON report checks the engine inventory and detected player evidence. The armory drill buys and sells all catalog items. The lineup shows both teams and their buildings at close range. Only `match` is a complete five-a-side bot game. The other recordings stage specific encounters through normal inputs. The map tour visits the same landmarks from both teams at three zooms. Omit `--record` and choose a new output directory to reuse recordings. The full gallery needs about 900 MiB.

The scoring check takes seat 2 at ticks 1500–1800 and carries previous labels forward as a deliberately simple prediction. It scores visible attack phases and casts, joins adjacent visible homing shots and impacts by observed source and victim, excludes ambiguous duplicates and measures health-fraction and cooldown errors with availability masks. These are alignment checks. The predictor uses previous labels, so its score says nothing about a vision model.

## Verify player behavior

From the fork root, use the play environment above. Run these checks when changing input, visibility, observations, rendering or playback.

```sh
.venv/bin/python -m pytest -q -rs python/tests/test_arena.py python/tests/test_visuals.py python/tests/test_farming.py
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
cargo test --locked --release -- --ignored --skip bench_
cargo test --locked --release --test full_game bench_bot_game_is_fast -- --ignored
cargo build --locked --release -p moba-cli
.venv/bin/ruff check python art
.venv/bin/ruff format --check python art
.venv/bin/mypy
.venv/bin/python -m pytest -q python/tests replay/tests
```

The existing HTTP tests use loopback servers.
