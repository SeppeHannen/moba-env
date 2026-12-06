# moba-env

moba-env is a 5v5 MOBA built as a reinforcement-learning environment and benchmark.
It has the strategic shape of the genre (three lanes, two jungles, river objectives, towers, minion waves, five roles, fog of war) with an original map, champions, names, and numbers.
It tests two things at once: individual play in lane, and team play under fog of war, meaning communication, rotations, objective calls, and vision control.
The reward is verifiable: a match ends in a win or a loss.

This repository is milestone 1: the deterministic headless engine, scripted bots for every role, and a command-line tool.
The Python bindings (`MobaEnv` with reset and step), the language-model harness, and match recording are milestone 2 and do not exist yet.
The replay viewer and leaderboard are milestone 3.
The full design is in [docs/superpowers/specs/2026-12-05-moba-env-design.md](docs/superpowers/specs/2026-12-05-moba-env-design.md).

## Why

Language models and RL policies can be compared on the same game with the same action model.
Agents give standing orders (push a lane, attack a unit, take an objective, retreat) and immediate actions (cast, buy, ward, ping), and a low-level controller carries them out tick by tick.
A language model can decide once every few game seconds and an RL policy every few ticks.
The simulation is deterministic given a seed and the stream of orders, so every match can be replayed exactly.
A full 30-minute scripted game takes about 1.6 seconds single-threaded in a release build, which leaves room for self-play.

## Layout

- `crates/moba-core`: the simulation as a library, with no file, network, or clock access and no dependencies.
- `crates/moba-cli`: the `moba` binary, which plays bot matches, measures them against the pacing targets, tunes balance, and renders SVG images.
- `docs/balance-log.md`: every balance round, what missed, what changed, and the result.

## Building and testing

You need Rust 1.88 or newer (the `rust-version` in `Cargo.toml`).

```sh
cargo build --release
cargo test
```

The full check run before every commit:

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

Some tests play many full matches or measure speed, so they are ignored by default and meant for release builds.
The correctness ones, which CI runs too, check that 80 bot games hit every pacing target and that every level 6 mirror duel lands in its target range:

```sh
cargo test --release -- --ignored --skip bench_
```

The timing ones, named `bench_`, check that one full match simulates in under 2 seconds and that the hot paths (pathfinding, vision, the controller) stay fast.
Run them apart from everything else and one at a time, since the 80-game test uses every core and would slow them down:

```sh
cargo test --release -- --ignored bench_ --test-threads 1
```

## Command-line tool

Run any command with `cargo run --release -p moba-cli -- <command>`, or build once and call `target/release/moba <command>`.
Every command takes `--help`.

### `run`: one bot match

Plays one match with a scripted bot in every seat and prints the result and a line per seat.
`--decide-every` sets the ticks between each bot's decisions (default 10, half a second).

```
$ moba run --seed 1
seed 1: Blue wins (core destroyed) at 32:36, balance version 3

seat  team  role     champion     K/D/A  minions    gold  level
0     Blue  Top      Gravel       0/0/0      138   11379     18
1     Blue  Jungle   Thorn        1/0/0       11   11071     13
2     Blue  Mid      Vesper       0/0/0      112   10396     18
3     Blue  Bot      Quill        0/0/0      120   11017     17
4     Blue  Support  Mender       0/0/0       24    8320     12
5     Red   Top      Gravel       0/0/0      138   10046     18
6     Red   Jungle   Thorn        0/0/0       10    9973     12
7     Red   Mid      Vesper       0/0/0      130    9846     18
8     Red   Bot      Quill        0/0/0      109    9365     16
9     Red   Support  Mender       0/1/0       46    7775     12
```

### `stats`: many matches against the pacing targets

Plays one match per seed in parallel, prints every metric against its spec section 6.13 target, and exits with 1 if any target is missed.
The duel rows come from a sandbox mirror duel at level 6 with no items.

```
$ moba stats --games 80
80 bot games (seeds 1 to 80), bots deciding every 10 ticks, balance version 3

metric                                           value  target        status
game length (median)                          29.9 min  25 to 35 min  ok
games ending by core destruction                 93.8%  80 to 100%    ok
Blue win rate                                    50.0%  40 to 60%     ok
laner level at 6 min (median)                      6.0  5 to 7        ok
laner level at 16 min (median)                    12.0  10 to 12      ok
laner level at 35 min (median)                    17.0  17 to 19      ok
laner gold per minute (median)                   323.9  300 to 400    ok
jungle gold per minute (median)                  326.2  280 to 360    ok
support gold per minute (median)                 266.4  200 to 280    ok
first item costing 2,500 or more (median)     11.3 min  9 to 13 min   ok
mirror duel time-to-kill at level 6 (Gravel)     9.9 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Thorn)     11.1 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Vesper)    11.4 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Quill)     11.2 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Mender)    10.9 s  6 to 12 s     ok
time-to-kill of champion kills (median)          7.2 s  6 to 15 s     ok
first outer tower destroyed (median)          15.5 min  10 to 16 min  ok
gold leader at 15 min loses                      35.0%  15 to 35%     ok

every target met
```

### `tune`: search balance knobs

Starts from the defaults and searches 15 knobs (minion gold, passive gold, the experience curve, item costs, HP and AD growth, tower HP and damage, minion HP growth, respawn time) one step at a time, keeping each move that brings the metrics closer to their targets.
It prints progress to stderr, then the best values and their summary.
It does not change any file: copy the values you want into `balance.rs`.
A small run, with only 4 games per evaluation, trimmed:

```
$ moba tune --games-per-eval 4 --iters 1
defaults: objective 2.081
iteration 1: minion gold (melee) 26.000 -> 24.000, objective 0.958
iteration 1: passive gold per second 3.000 -> 2.750, objective 0.300
iteration 1: champion AD growth multiplier 1.000 -> 1.100, objective 0.073
iteration 1: respawn base seconds 4.000 -> 5.000, objective 0.000
best objective 0.000 after 1 iterations, 4 games per evaluation (seeds 1 to 4)
knob                              default        best
minion gold (melee)                26.000      24.000
minion gold (caster)               16.000      16.000
...
```

Use at least 40 games per evaluation for real tuning, and check the result on 80; 4 games are too few to trust.

### `bench`: simulation speed

Plays default matches one after another on one thread.

```
$ moba bench --games 3
seed 1: 32:36 of game in 1.41 s
seed 2: 37:59 of game in 1.61 s
seed 3: 33:30 of game in 1.45 s
3 games: 27949 ticks per second, 1.49 s per game
```

### `render-map` and `render-state`: SVG images

`render-map` draws the map: lanes, walls, bushes, camps, pits, and structures.
`render-state` plays a bot match to a game time and draws every unit, shading what Blue cannot see.

```
$ moba render-map --out map.svg
wrote map.svg
$ moba render-state --seed 1 --at 900 --out state.svg
wrote state.svg
```

### `version`

```
$ moba version
moba 0.1.0
```

## Rules in brief

Spec section 6 has the full rules; this is the outline.

- Ten seats, Blue then Red: top, jungle, mid, bot, support.
  Seat decides role and champion, and v1 is a mirror match: Gravel (top bruiser), Thorn (jungle skirmisher), Vesper (mid mage), Quill (bot marksman), and Mender (support).
- The game runs at 20 ticks per second on a 12,000 by 12,000 map, with a 40-minute cap decided by structures destroyed, then team gold.
- Each lane has an outer, inner, and base tower and a barracks per team; two core towers guard each core, and destroying the enemy core wins.
- Minion waves spawn every 30 seconds; each team's jungle has two buff camps and four small camps.
- Two epic monsters sit on the river: Ember gives permanent damage stacks, and Titan gives a 3-minute blessing that makes the team and its minions much stronger.
- Champions earn gold and experience, reach level 18, learn four abilities with ranks, and buy from 15 flat items plus potions and sentry wards in their fountain.
- Fog of war follows sight radii, walls, bushes, and wards; structures and objective timers are always visible.
- Every number lives in one versioned `Balance` value (`crates/moba-core/src/balance.rs`), and every match result records the balance version it was played on.

## Balance workflow

The spec (section 6.13) sets pacing targets instead of picking numbers one at a time: game length, levels and gold over time, time to the first big item, duel and in-game time-to-kill, first tower, and how often the early gold leader loses.
Balance changes follow a loop.

1. Measure: `moba stats --games 80` plays seeds 1 to 80 and prints every metric against its target; `--seed-start 81 --games 40` gives a held-out check on seeds the numbers were not tuned against.
2. Fix behaviour first: when a miss comes from bots playing badly (for example games stalling because nobody pushes), fix the bot and add a regression test.
3. Derive numbers on paper from the targets, then let `moba tune` search the economy, growth, and structure knobs.
4. Edit the defaults in `crates/moba-core/src/balance.rs`, measure again, and record the round in `docs/balance-log.md`.
5. Bump `Balance.version` once per released balance, so results from different balances are never mixed.

The ignored test `bot_games_hit_targets` holds the defaults to every target.
