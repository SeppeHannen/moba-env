# Replay inspector

From the moba-env repository root, build the CLI and install the [Python bindings](../README.md#python). Record a bot match into a new directory or skip the recording step if you have a completed replay.

```sh
cargo build --locked --release -p moba-cli
uv sync --locked
uv run --no-sync moba-env run matches/bots.toml --out replay/runs/my-match
uv run --no-sync python -m replay replay/runs/my-match/replay.jsonl
```

Open `replay/runs/my-match/replay.html` in a recent browser. The file works offline. It starts paused 15 seconds before the first kill, or at the beginning if there are no kills. Press Home to start from zero.

With the bindings already active, use `python -m replay replay/runs/my-match/replay.jsonl`. It creates or replaces `replay.html` next to the input. Pass `-o replay/runs/another.html` to choose another file or `--moba PATH` for another build of the matching renderer. Exporting a full match takes longer than playback setup because it reconstructs all ten champions at every tick.

## Controls

| Control | Action |
| --- | --- |
| Space, speed menu | Play or pause at 0.25× through 32× |
| Timeline, left and right arrows | Seek anywhere or jump ten seconds |
| Tick field, comma and period | Enter an exact tick or step one tick at a time |
| Home, End | Go to the initial or final state |
| Markers, event log | Jump to a kill, objective spawn or capture, or structure loss. The log separates overlapping events. |
| Legend and previous/next buttons | Filter categories and visit matching events |
| Champion on map or roster | Inspect health, mana, items, buffs, combat stats, skills and cooldowns. Click a skill for its description. |
| F, wheel, drag, Escape | Follow the selected champion, zoom, pan or fit the map |

The display is a tactical spectator view. Champion badges separate in crowds, with a line back to the actual position when the badge moves clear of it. Role crests are shared by both teams. The ring color identifies the team. Times in the tick field are exact. Health, mana, gold and countdowns are rounded for display.

## Data contracts

- The [file recorder](../python/moba_env/llm/record.py) and [timeline reader](timeline.py) share the format-1 [record definitions](../python/moba_env/recording.py). The codec decodes each JSON line into a specific record type. Unknown fields, invalid tags and malformed values are errors. The engine verifier checks simulation results, command order and any accompanying transcripts.
- The [adapter](adapter.py) reconstructs completed matches on the installed engine’s map without running fresh bots. State at tick T precedes commands at T. An event emitted during T is visible at T + 1. Every recorded checkpoint must match the reconstructed state hash.
- The [spectator contract](interface.py) defines schema 2. Frames must cover every tick from zero through the final tick, exactly once and in order. The adapter labels teams, seats, ability slots and objectives at the engine boundary. The viewer reads those identities directly. Seeds are decimal strings so that JavaScript retains all 64 bits.
- World positions use a bottom-left origin. The [terrain reader](terrain.py) uses the engine renderer's top-left SVG coordinates. The exporter embeds 100 frames per independently compressed block so the browser can seek directly to the requested tick.
- Full-state spectator files include both teams' unseen information. Keep them out of policy inputs and under the ignored `replay/runs/` directory. The exporter omits model transcripts and configuration.

## Checking changes

After changing engine revisions, rebuild the renderer and bindings together. Use a matching revision to export a recording. Existing HTML exports contain their own data and viewer.

Regenerate the browser declarations after editing the spectator contract. The tests fail if the checked-in declarations differ. TypeScript 5.9 is only needed to check the viewer source.

```sh
uv run --no-sync python -m replay.declarations
uv run --no-sync mypy --strict python/moba_env replay
uv run --no-sync pytest python/tests replay/tests -q
npx --package typescript@5.9.3 tsc -p replay/viewer
```
