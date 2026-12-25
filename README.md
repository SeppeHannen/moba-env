# moba-env

[Play a match, record controls or inspect paired pixels and player data](python/moba_env/arena/README.md).

moba-env is a 5v5 MOBA built as a reinforcement-learning environment and benchmark.
It has the strategic shape of the genre (three lanes, two jungles, river objectives, towers, minion waves, five roles, fog of war) with an original map, champions, names, and numbers.
It tests two things at once: individual play in lane, and team play under fog of war, meaning communication, rotations, objective calls, and vision control.
The reward is verifiable: a match ends in a win or a loss.

Milestone 1 built the deterministic headless engine, scripted bots for every role, and the `moba` command-line tool.
Milestone 2 is done: the Python bindings (`MobaEnv` with reset and step), the language-model harness that plays a match between models behind OpenAI-compatible endpoints, match recording, replay verification, and the `moba-env` command-line tool.
What is left of the validation the spec asks for is listed under [Validation still to run](#validation-still-to-run).
The replay viewer and leaderboard are milestone 3.
The version 5 match and pacing samples below predate the shop and lane changes. See [the balance log](docs/balance-log.md) for updated measurements.
The full design is in [docs/superpowers/specs/2026-12-05-moba-env-design.md](docs/superpowers/specs/2026-12-05-moba-env-design.md).

The [ten-wave farming drill](python/moba_env/arena/README.md#ten-wave-farming) uses the player controls and ordinary economy. Its replay report tracks individual attacks and awards. The strategic action model below belongs to the scripted and language-model harness.

## Why

Language models and RL policies can be compared on the same game with the same action model.
Agents give standing orders (push a lane, attack a unit, take an objective, retreat) and immediate actions (cast, buy, ward, ping), and a low-level controller carries them out tick by tick.
A language model can decide once every few game seconds and an RL policy every few ticks.
The simulation is deterministic given a seed and the stream of orders, so every match can be replayed exactly.
A full 30-minute scripted game takes about 1.6 seconds single-threaded in a release build, which leaves room for self-play.

## Layout

- `crates/moba-core`: the simulation as a library, with no file, network, or clock access and no dependencies.
- `crates/moba-cli`: the `moba` binary, which plays bot matches, measures them against the pacing targets, tunes balance, and renders SVG images.
- `crates/moba-py`: the Python extension module `moba_env._core`, which wraps the engine.
- `python/moba_env`: the Python package: `MobaEnv`, the language-model harness (`moba_env.llm`), replay verification (`moba_env.replay`), and the `moba-env` command.
- `matches/`: example match configs.
- `docs/balance-log.md`: every balance round, what missed, what changed, and the result.

## Building and testing

You need Rust 1.88 or newer (the `rust-version` in `Cargo.toml`).
`rust-toolchain.toml` pins the toolchain the checks run on (Rust 1.100.0, with rustfmt and clippy); rustup installs it on the first `cargo` call, so local checks lint exactly as CI does.

```sh
cargo build --release
cargo test
```

The full check run before every commit:

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

`cargo test` also runs the Rust examples in this README, so they cannot fall out of date.

Some tests play many full matches or measure speed, so they are ignored by default and meant for release builds.
The correctness ones, which CI runs too, check that 400 bot games (seeds 1 to 400) hit every pacing target and that every level 6 mirror duel lands in its target range:

```sh
cargo test --release -- --ignored --skip bench_
```

The timing ones, named `bench_`, check that one full match simulates in under 2 seconds and that the hot paths (pathfinding, vision, the controller) stay fast.
Run them apart from everything else and one at a time, since the 400-game test uses every core and would slow them down:

```sh
cargo test --release -- --ignored bench_ --test-threads 1
```

### Python

The Python side needs [uv](https://docs.astral.sh/uv/) (CI uses 0.13.13) and the Rust toolchain above.
`uv sync` installs the Python that `.python-version` names (3.15), creates `.venv`, builds the extension module with maturin, and installs the package with its development tools:

```sh
uv sync
```

`uv run` rebuilds the extension whenever a Rust file changes, so there is no separate build step.
The Python checks, also run before every commit:

```sh
uv run ruff check python && uv run ruff format --check python && uv run mypy && uv run pytest python/tests -q
```

The tests run the Python examples in this README too.

## Command-line tool

Run any command with `cargo run --release -p moba-cli -- <command>`, or build once and call `target/release/moba <command>`.
Every command takes `--help`.

### `run`: one bot match

Plays one match with a scripted bot in every seat and prints the result and a line per seat.
`--decide-every` sets the ticks between each bot's decisions (default 10, half a second).

```console
$ moba run --seed 1
seed 1: Red wins (core destroyed) at 33:09, balance version 5

seat  team  role     champion     K/D/A  minions    gold  level
0     Blue  Top      Gravel       0/0/1      109   10673     18
1     Blue  Jungle   Thorn        2/0/1       16   11913     14
2     Blue  Mid      Vesper       0/1/0      132   10865     18
3     Blue  Bot      Quill        1/0/2      113   11716     18
4     Blue  Support  Mender       0/0/2       79    9806     15
5     Red   Top      Gravel       0/0/1      122   11247     18
6     Red   Jungle   Thorn        1/0/0       43   11963     15
7     Red   Mid      Vesper       0/1/1      155   12016     18
8     Red   Bot      Quill        0/1/1       98   10167     16
9     Red   Support  Mender       0/1/1       71    9528     14
```

### `stats`: many matches against the pacing targets

Plays one match per seed in parallel, prints every metric against its spec section 6.13 target, and exits with 1 if any target is missed.
The duel rows come from a sandbox mirror duel at level 6 with no items.
The levels at 6, 16, and 35 minutes come from the games that lasted that long, and the Blue win rate needs 40 or more games: with fewer, it reads n/a and misses.

```console
$ moba stats --games 400
400 bot games (seeds 1 to 400), bots deciding every 10 ticks, balance version 5

metric                                           value  target        status
game length (median)                          29.1 min  25 to 35 min  ok
games ending by core destruction                 97.5%  80 to 100%    ok
Blue win rate                                    52.8%  40 to 60%     ok
laner level at 6 min (median)                      6.0  5 to 7        ok
laner level at 16 min (median)                    12.0  10 to 12      ok
laner level at 35 min (median)                    18.0  17 to 19      ok
laner gold per minute (median)                   322.6  300 to 400    ok
jungle gold per minute (median)                  325.1  280 to 360    ok
support gold per minute (median)                 267.0  200 to 280    ok
first item costing 2,500 or more (median)     11.9 min  9 to 13 min   ok
mirror duel time-to-kill at level 6 (Gravel)     9.9 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Thorn)     11.1 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Vesper)    11.4 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Quill)     11.2 s  6 to 12 s     ok
mirror duel time-to-kill at level 6 (Mender)    10.9 s  6 to 12 s     ok
time-to-kill of champion kills (median)          7.4 s  6 to 15 s     ok
first outer tower destroyed (median)          15.0 min  10 to 16 min  ok
gold leader at 15 min loses                      30.8%  15 to 35%     ok

every target met
```

### `tune`: search balance knobs

Starts from the defaults and searches 15 knobs (minion gold, passive gold, the experience curve, item costs, HP and AD growth, tower HP and damage, minion HP growth, respawn time) one step at a time, keeping each move that brings the metrics closer to their targets.
It prints progress to stderr, then the best values and their summary.
It does not change any file: copy the values you want into `balance.rs`.
A small run, with only 4 games per evaluation, trimmed:

```console
$ moba tune --games-per-eval 4 --iters 1
defaults: objective 5.299
iteration 1: minion gold (melee) 26.000 -> 28.000, objective 5.000
best objective 5.000 after 1 iterations, 4 games per evaluation (seeds 1 to 4)
knob                              default        best
minion gold (melee)                26.000      28.000
minion gold (caster)               16.000      16.000
...
```

Use at least 40 games per evaluation for real tuning, and check the result on 400; 4 games are too few to trust.
Under 40 games per evaluation the Blue win rate has no value, so every evaluation counts it as missing, which adds 5 to each objective (as above) and steers no knob.

### `bench`: simulation speed

Plays default matches one after another on one thread.

```console
$ moba bench --games 3
seed 1: 33:09 of game in 1.46 s
seed 2: 31:11 of game in 1.25 s
seed 3: 40:00 of game in 1.69 s
3 games: 28440 ticks per second, 1.47 s per game
```

### `render-map` and `render-state`: SVG images

`render-map` draws the map: lanes, walls, bushes, camps, pits, and structures.
`render-state` plays a bot match to a game time and draws every unit, shading what Blue cannot see.

```console
$ moba render-map --out map.svg
wrote map.svg
$ moba render-state --seed 1 --at 900 --out state.svg
wrote state.svg
```

### `version`

```console
$ moba version
moba 0.1.0
```

## Python environment

`MobaEnv` is a multi-agent environment in the PettingZoo parallel shape.
The seats you leave out of `bot_seats` are yours: `step` issues their commands, plays some ticks, and returns observations, rewards, terminations, truncations, and infos, each a dict keyed by seat.
The reward is 0 until the game ends, then +1 for the winners, -1 for the losers, and 0 for all on a draw.
Commands and observations are plain dicts; `python/moba_env/_core.pyi` documents every key.

```python
from moba_env import MobaEnv

# Bots play every seat but Blue top (seat 0); the time cap ends the match at 5:00.
env = MobaEnv(bot_seats=range(1, 10), max_game_secs=300)
observations = env.reset(seed=7)
push = {"type": "push", "lane": "top"}
done = False
while not done:
    me = observations[0]["me"]
    commands = []
    # At the start, and after each respawn, which resets the standing order to hold.
    if me["respawn_secs"] is None and me["order"] != push:
        commands.append(push)
    # Issue the commands, then play 20 ticks (one game second).
    observations, rewards, terminations, truncations, infos = env.step({0: commands}, ticks=20)
    done = terminations[0]
me = observations[0]["me"]
print(f"level {me['level']}, {me['gold']:.0f} gold, reward {rewards[0]}")
```

## Rust API

The same game from Rust, through `moba-core`: `Game::new` starts a match from a `GameConfig`, `observe` shows a seat what its team sees, `issue_observed` gives its champion a command, and `tick` plays one tick (there are 20 a second).
Unit ids in observations and in `issue_observed` are the observing team's own, so they say nothing about units the team has not seen.
`BotSeats` plays any seats you give it with the scripted bots.

```rust
use moba_core::{BotSeats, Command, Game, GameConfig, Lane, Seat, StandingOrder, TICKS_PER_SEC};

let mut game = Game::new(GameConfig {
    seed: 7,
    max_game_secs: 600,
    ..GameConfig::default()
});
// Bots play every seat but Blue top (seat 0), each deciding every 10 ticks.
let me = Seat(0);
let mut bots = BotSeats::for_seats(&game, 10, &Seat::ALL[1..]);
let push = Command::Order(StandingOrder::Push(Lane::Top));
assert_eq!(game.issue_observed(me, push), Ok(()));
// Play the first minute.
while game.tick < 60 * TICKS_PER_SEC {
    bots.decide(&mut game);
    game.tick();
}
let seen = game.observe(me, 0);
assert_eq!(seen.me.order, StandingOrder::Push(Lane::Top));
println!(
    "{}: level {}, {:.0} gold, near {}",
    seen.game_secs, seen.me.level, seen.me.gold, seen.me.nearest_landmark
);
```

## Language-model matches

The harness plays a match whose seats are models behind OpenAI-compatible chat-completions endpoints (hosted APIs, OpenRouter, or self-hosted vLLM and SGLang), scripted bots, or stubs that send a fixed reply.
Every model seat gets the same scaffold: a system prompt with the rules, its role and champion kit, the landmarks, and the decision format, and each decision a user message with its observation as text, its notes, its last few decisions with what came of each, and its team's chat.
The decision format's examples are written for the seat's own team: Red's are Blue's mirrored across the map, their points reflected and the team word in a camp's name swapped, so a mirror match favours neither side.
The model seats all decide at the same tick, every `decision_interval` game seconds, with their calls running at once while the game is paused, so response time never changes play.
A reply is plain-text JSON (a standing order, actions, an optional chat line of up to 200 characters, and notes); the last JSON object in it is the decision, and one that cannot be read keeps the previous standing order and counts as invalid.
A reply the provider cut at the output token cap counts as a cap hit instead, and the model's next message says so.

### Running a match

`moba-env run CONFIG --out DIR` plays the match a config describes and writes it into DIR, which must be new or empty.
Four configs are in `matches/`:

- `bots.toml`: ten scripted bots, the same game as `moba run --seed 1`; it needs no model or key.
- `stub.toml`: Blue's five seats are stubs that push their lanes (the jungler mid, the support bot), and Red is bots; it runs the whole harness, prompts and transcripts included, without a model or key.
- `qwen-vs-inkling.toml`: a template for a match between two models, Qwen as Blue and Inkling as Red.
- `first-match.toml`: the template filled in for the first real match, Qwen4 Max as Blue and Inkling as Red, both through OpenRouter on one key; its header says how to run it.

To set up a match between models, fill in the lines marked `FILL IN` in the template: each team's `base_url`, `model`, and `api_key_env`, the name of the environment variable that holds its key.
Keys never go in the config: export them in your shell.

```sh
export QWEN_API_KEY=...
export INKLING_API_KEY=...
uv run moba-env run matches/qwen-vs-inkling.toml --out runs/qwen-vs-inkling
```

Before any game is played, a preflight checks that the key variable of every `llm` seat is set, then sends each endpoint the request its first seat makes in the first round, with the seat's `temperature`, `max_tokens`, and `extra`, its system prompt, and its first user message, and checks that the reply has text.
If not, the run stops with a message naming the seats, the endpoint, the HTTP status, and what the endpoint said, so a parameter the model does not take or a key it refuses stops the run before it starts.
Seats with the same request settings for the same model share an endpoint; a seat that changes any of them is checked apart.
It first prints how many endpoints it checks, as it can wait up to an endpoint's `timeout_s` for an answer.
`--no-preflight` skips the request (the key variables must still be set).
`runs/` is ignored by git.

While the match plays, `run` prints a row every game minute and at the end: the game time, each team's kills and the enemy structures it has destroyed, and, when a model plays any seat, the decisions the model seats have made so far, those whose call timed out (`timeouts`) or timed out after getting an HTTP 429, or a 402 with a `Retry-After` header, on any HTTP attempt of the attempt that counts (`rate-limited`), the failed calls made again (`failed`), the replies that could not be read (`invalid`), and those cut at the output token cap (`capped`).
At the end it prints the result, a row per seat, and, when a model plays any seat, a row per model seat with the same counts, its model's commands the rules refused (`rejected`), chat messages, prompt and completion tokens, cost, and mean and 95th-percentile latency of the calls that brought a reply.
The result line says how long the match took to play by the wall clock and, if the machine slept meanwhile, how long it was awake, as in `played in 2 h 10 min, 1 h 40 min awake`.
The stub example, trimmed:

```console
$ uv run moba-env run matches/stub.toml --out runs/stub
Blue stub vs Red bot, seed 1, time cap 40:00

       kills       structures
 time  blue   red  blue   red  decisions  timeouts  rate-limited  failed  invalid  capped
 1:00     0     0     0     0         75         0             0       0        0       0
 2:00     0     5     0     0        150         0             0       0        0       0
...
21:00     0    77     0     9       1575         0             0       0        0       0
21:53     0    80     0    13       1645         0             0       0        0       0

seed 1: Red wins (core destroyed) at 21:53, balance version 5, played in 1.5 s

seat  team  role     champion  player    K/D/A  minions   gold  damage  level
0     Blue  Top      Gravel    stub     0/17/0       31   4633       0     11
1     Blue  Jungle   Thorn     stub     0/19/0       47   5053       0      9
2     Blue  Mid      Vesper    stub     0/13/0       38   4794       0     10
3     Blue  Bot      Quill     stub     0/15/0       42   4923       0     10
4     Blue  Support  Mender    stub     0/16/0       54   5150       0     10
5     Red   Top      Gravel    bot      17/0/0      101  16600   27681     18
6     Red   Jungle   Thorn     bot       3/0/5        8  10264    4492     11
7     Red   Mid      Vesper    bot      26/0/4      111  21868   32894     18
8     Red   Bot      Quill     bot     17/0/14       84  18364   17568     18
9     Red   Support  Mender    bot     17/0/15       64  18144   19323     17

seat  decisions  timeouts  rate-limited  failed  invalid  capped  rejected  chat  tokens in  tokens out  cost  latency    p95
0           329         0             0       0        0       0        79     0          -           -     -    0.0 s  0.0 s
1           329         0             0       0        0       0        78     0          -           -     -    0.0 s  0.0 s
2           329         0             0       0        0       0        61     0          -           -     -    0.0 s  0.0 s
3           329         0             0       0        0       0        62     0          -           -     -    0.0 s  0.0 s
4           329         0             0       0        0       0        71     0          -           -     -    0.0 s  0.0 s

wrote runs/stub
```

The stubs' rejected commands are their push orders sent while dead, which the rules refuse.

`run` exits with 0 when the match is played, and with 1 and a one-line message on stderr for a config that cannot be played, a failed preflight, an out path that is a file or a directory that is not empty, or a match aborted because its model calls were refused or kept failing (see below) or because the directory could not be written, as on a full disk.
Whatever aborts a match, a failed write included, the abort writes what it can of `result.json` and the replay's tail; if any of that fails too, the message says so rather than that the directory holds the match so far.
Ctrl-C, `kill` (SIGTERM), or a closed terminal (SIGHUP) aborts the match and exits with 128 plus the signal's number, 130, 143, or 129; the directory then holds the match so far, `result.json` says `aborted`, and the replay verifies up to where it stopped.
The calls of the round it stopped in that had come back count and are transcribed as those of a round its calls abort (see below); a call cut off in flight brought back nothing to count, though its provider may bill what it had begun.
A signal that comes once the match has ended leaves it ended, and the message says so.
Output that nothing reads any more, as under `| head -1`, stops being printed, and the match plays on and is recorded to its end.

A match between models is large and slow.
Each call sends about 22 KB: the seat's system prompt, about 17 KB, and a user message of 2.5 to 5.5 KB, more when the model writes long notes or its teammates chat.
At about 4 characters a token, a 35-minute match at the default 4-second `decision_interval`, 525 rounds of 10 calls, sends some 29 million prompt tokens, and a pairing played on both sides twice that, before the completion and reasoning tokens.
Each round waits for its slowest call, up to `timeout_s`, and a progress row comes every 15 rounds, so at 10 seconds a round a row takes 2.5 minutes and the match about an hour and a half.
From the first round on, `tail -f DIR/transcripts/seat-0.jsonl` prints each of seat 0's calls as it is written.
Run it under `tmux` or `screen`, or with `nohup`, where a closed terminal or a dropped ssh connection does not stop it.
A match survives the machine sleeping, as when a laptop's lid is closed: the game does not advance while it sleeps, and a call in flight across a sleep is made again, so it counts as neither a timeout nor a failed call.
The monotonic clock stops while the machine sleeps and the wall clock does not, so a call over which the wall clock ran more than 10 seconds ahead spanned a sleep; it is made again up to 3 times, and its transcript line lists the attempts dropped in `slept_attempts`.
After a sleep, whether during a call or between two, an adapter closes its pooled connections before its next call, as one that looks fresh to the pool may have been dropped by a NAT or firewall while the machine slept.

A call its provider fails is not the model's decision, so it is made again within its round while the game waits.
That is a call that still fails after the adapter's own `retries` with an HTTP 408, 429, or 5xx, a 402 with a `Retry-After` header, a connection error, a reply that cannot be read, or an error the provider sends in place of a reply, as OpenRouter does with HTTP 200 when generation fails partway.
The round tries its failed calls again after 1 second, then 2, 4, and so on up to 60 seconds between tries, for up to 15 minutes awake: most provider incidents clear within that, and a longer one aborts the match rather than leave it paused for hours.
`run` prints a line as the round starts waiting, naming the seats, their endpoint, and the error, as in `4:12 waiting on seat 2 (m at URL): gave up after 5 attempts; last error: HTTP 503: ...; trying again for up to 15 min`, and another once they answer again.
Each failed attempt counts in the seat's `adapter_errors`, and its tokens, if any, in the seat's tokens too.
Once the call gets a reply or times out, its transcript line lists the attempts its provider failed before that in `failed_attempts`; a call still failing when its round aborts the match has no transcript line, so its failed attempts show in `adapter_errors` alone.
Any other HTTP 4xx, such as 400, 401, 403, 404, 422, or a 402 without a `Retry-After` header, refuses the request itself (a parameter the model does not take, a key it does not accept, credits run out), so making it again cannot help, and the match is aborted at once.
A 402 with a `Retry-After` header is a limit on spending that clears, as OpenRouter's in-flight budget does once the requests running at once settle, so it is waited out as a 429 is.
So is an HTTP 3xx, a redirect, which is not followed: it says the `base_url` is wrong, as `http` for `https`, and the error names where it points.
An aborted match's `result.json` has `end_reason` `"aborted"` and an `abort_reason` that names the seats, the endpoint (its model and base URL, never the key), the HTTP status, and what the endpoint said; the replay verifies up to where it stopped, and `run` exits with 1.
The calls of the round it stopped in still count their tokens and the attempts their provider failed, and each that got a reply or timed out is in its transcript, issuing nothing.
A call that times out is the model's, as a slow model plays slowly: it counts as a timeout and keeps the previous standing order.
As the model never read that call's message, its next one shows again the chat and the announcements and pings it held.
A message carries at most the newest 20 chat messages and the announcements and pings of the last 5 rounds, so a seat whose calls keep timing out is not sent ever longer messages; one that leaves older ones out says so in a line.

### Both sides of the map

One match is not a fair comparison, because the two sides of the map differ.
Spec section 2 asks that every model get the same scaffold, the same observation format, and both sides of the map across a series.
There is no series command yet (it is milestone 3), so play each pairing twice: run the template, then a copy with the bodies of `[teams.blue]` and `[teams.red]` swapped, so that each model plays each side, into another directory.

### Match config

A match config is a TOML file.
Its top-level keys:

| Key | Default | What it sets |
| --- | --- | --- |
| `seed` | required | The game seed, an integer from 0 to 2^64 - 1. |
| `decision_interval` | `4.0` | Game seconds between the model seats' decisions: above 0 and a whole number of ticks (20 a second), so a multiple of 0.05. |
| `max_game_secs` | `2400` | The time cap in game seconds, an integer from 1 to 2^32 - 1. At the cap, more structures destroyed wins, then more gold earned. |
| `history_decisions` | `3` | How many of its past decisions, each with what came of it, a model seat is shown; 0 or more. |
| `auto_level` | `true` | Whether the skill points a model seat leaves unspent are spent for it, by its champion's level order. |
| `bot_decide_every_ticks` | `10` | Ticks between a bot seat's decisions, an integer from 1 to 2^32 - 1. |
| `teams` | required | The tables `[teams.blue]` and `[teams.red]`, both required. |

A team table holds seat keys for its five seats, and two keys of its own:

| Key | Default | What it sets |
| --- | --- | --- |
| `chat` | `true` | Team chat for the team: each model seat's chat line reaches its teammates at their next decision, or, for one whose call then times out, the decision after. Only teammates a model plays read chat, so a model seat whose teammates are all bots has chat off. |
| `roles` | none | One table per role, `[teams.blue.roles.support]` and so on (`top`, `jungle`, `mid`, `bot`, `support`), with seat keys for that role's seat, over the team's. |

The seat keys, and the kinds of seat that use each:

| Key | Used by | Default | What it sets |
| --- | --- | --- | --- |
| `kind` | all | required | `"llm"`, a model behind an OpenAI-compatible endpoint; `"bot"`, the engine's scripted bot; or `"stub"`, a fixed reply. |
| `label` | all | the model, `"bot"`, or `"stub"` | The player's name in results and the replay. |
| `base_url` | llm | required | An http(s) URL with a host; requests go to `<base_url>/chat/completions`. |
| `model` | llm | required | The model id sent with each request. |
| `api_key_env` | llm | none | The environment variable that holds the API key, sent as a bearer token. Without it no key is sent. |
| `temperature` | llm | none | A number of at least 0. Without it the request leaves it out, so the provider's default applies. |
| `max_tokens` | llm | none | A cap on each reply's tokens, an integer of at least 1. Without it the provider's default applies. |
| `timeout_s` | llm | `120.0` | Wall-clock seconds a decision's call may take, retries and waits included; above 0. A call that runs out keeps the previous standing order and counts as a timeout. |
| `retries` | llm | `4` | Retries after HTTP 429, a 402 with a `Retry-After` header, a 5xx, or a connection error, an integer of at least 0. They wait 1, 2, 4, 8 seconds and so on, or the `Retry-After` header up to 60 seconds. |
| `extra` | llm | none | A table of more request parameters, added to each request last. It may not set `model`, `messages`, or `stream`, and its values must be JSON. |
| `input_price_per_mtok` | llm | none | USD per million prompt tokens, at least 0, for `cost_usd`. Set both prices or neither. |
| `output_price_per_mtok` | llm | none | USD per million completion tokens, at least 0. |
| `cached_input_price_per_mtok` | llm | the input price | USD per million prompt tokens the provider served from its cache, at least 0; it needs the other two prices. Without it cached tokens cost the input price, so `cost_usd` is an upper bound. |
| `response` | stub | required | The reply the stub sends at every decision. |

A role's seat keys apply over its team's.
A table may set only the keys its kind uses (a role table that sets no `kind` has its team's), but a seat drops the keys it inherits that its kind does not use, so a `bot` support can sit in an `llm` team.
A role that gives its seat another kind, model, or base URL than its team's does not take the team's label, unless it sets its own.
An unknown key, a missing one, or a value of the wrong type or out of range stops the run with a message naming the key's path, such as `teams.red.model: missing`.

### Outputs

A match directory holds:

- `config.toml`: the config as it was read.
- `result.json`: the result, written when the match finishes or aborts.
  `winner` (`"blue"`, `"red"`, or `null` for a draw), `end_reason` (`"core_destroyed"`, `"time_cap"`, or `"aborted"`), `abort_reason` (why an aborted match was aborted, else `null`), `duration_secs` (game time), `seed`, `rules_version`, `balance_version`, `map_version`, `harness_version` (see below), `config` (the TOML text), and `teams`, each team's `gold_earned`, `xp` (the experience its champions have gained), `kills`, `structures_destroyed`, `ember_stacks`, and `titans`.
  Then `seats`, each with its `seat`, `team`, `role`, `champion`, `label`, and `kind`; its `kills`, `deaths`, `assists`, `minion_kills`, `monster_kills`, `damage_to_champions`, `gold_earned`, `objectives` (epic objectives it killed), and `commands_issued` and `commands_rejected`, every command issued for the seat, by its model, by `auto_level`, or by its bot, and those the rules refused.
  Each seat also says what its model did: `decisions`; `invalid_decisions`, the replies that could not be read, but for those cut at the output token cap, which are `cap_hits` whether they could be read or not; `invalid_decision_rate`, the invalid decisions over the replies received not cut at the cap; `finish_reasons`, how many replies ended for each reason the provider gave (`"stop"`, or `"length"` at the cap); `timeouts`, the calls that ran out of `timeout_s`, and apart from them `rate_limited_timeouts`, the timeouts of calls that got an HTTP 429, or a 402 with a `Retry-After` header, on any HTTP attempt of the attempt that counts (its `attempts`); `adapter_errors`, the attempts its provider failed, each made again but the last of a call still failing when its round aborted the match; `model_commands_rejected`, of the model's own commands those the rules refused; and `chat_messages`.
  The summed `prompt_tokens`, `cached_tokens` (those of the prompt tokens the provider served from its cache), `completion_tokens`, and `reasoning_tokens`, and `cost_usd`, count every attempt, as each was spent, those dropped for a sleep or a failure included.
  `cost_usd` prices the cached tokens at `cached_input_price_per_mtok`, or without it at the input price, an upper bound; `cached_tokens` lets the cost be priced again.
  `latency_s_mean` and `latency_s_p95` are of the calls that brought a reply, as a timeout's latency is its deadline.
  A value with nothing to count, such as the tokens of a stub, is `null`.
- `replay.jsonl`: one JSON object per line, each with a `type`.
  First the `header` (`format`, `seed`, `max_game_secs`, `rules_version`, `map_version`, `balance_version`, `engine_version`, `harness_version`, `config`, and `seats`, each seat's `kind` and `label`); then, in the order they come, `commands` (a `tick` and `entries`, the commands issued on it, each with its `tick`, `seat`, `source`, `command`, and `result`), `event` (a `tick` and the `event`), and `snapshot` (the whole state at tick 0, every 10 ticks, and at the end); and last `end` (the `outcome`) or `aborted` (the `reason` and the `tick`), each with `seat_stats`, every seat's stats.
- `transcripts/seat-<n>.system.txt`: the system prompt of each seat a model plays.
- `transcripts/seat-<n>.jsonl`: one line per call of that seat: `tick`, `game_secs`, `user_message`, the reply's `text` and `reasoning`, the `provider` and `model` that served it as the response names them (`null` when it names none; through OpenRouter, `provider` is the provider it routed the call to), `usage` (`prompt_tokens`, `cached_tokens`, `completion_tokens`, `reasoning_tokens`), `latency_s`, `attempts`, `slept_attempts` and `failed_attempts` (the attempts dropped before it, because the machine slept during each or its provider failed each, with each one's `provider`, `model`, `usage`, `latency_s`, `attempts`, `error`, and `timed_out`; the rest of the line is the attempt that counts), the reply's `finish_reason`, `error`, `timed_out`, the `decision` as read (`null` without a reply), and `issued`, each command issued from it with its result (`null` when accepted, else why it was refused).

Every line is written and flushed as it comes, so a match stopped midway leaves files that parse line by line.
A replay is large: its snapshots, every 10 ticks, come to about 1.7 MB a game minute, so about 60 MB for a 35-minute match.

### Verifying a replay

`moba-env verify REPLAY` plays a replay again on a fresh engine, issuing every recorded command at its tick, and checks that each snapshot, event, and command result comes out exactly as recorded, as do the outcome and each seat's stats at the end.
Each command must come from its seat's player: from source `bot` for a bot's seat, and for a model's from `agent` or, with `auto_level` on, `auto_level`.
At each round's tick, `verify` takes the model seats in the runner's order and, after each seat's own commands, spends its skill points again by the runner's own `auto_level` rule.
The replay's `auto_level` commands must be exactly those, and none where the rule spends none, at every round, whether or not the replay has commands at its tick, and a seat's own command must not come after them.
Only the round an aborted match stopped in may leave out the seats after the last one it has commands of, as the match may have stopped before their turns.
In a match directory, where the transcripts sit beside the replay, it checks them against it too.
Each seat a model plays must have a transcript line for each round, at the round's tick, in order, but the round an aborted match stopped in, which may have a line or not.
Each transcript line's reply must read again as the decision recorded beside it, and the commands the line issued, with their results, must be the replay's model commands for its seat and tick, in order.
A reply is read again only by the harness that recorded it: the header's `harness_version` is `moba_env.HARNESS_VERSION`, bumped with every change to the parser, the prompts, or the runner that alters what a reply reads as.
Under an older version, `verify` checks the rest but does not read the replies again, and its ok line says so: `...; transcripts recorded with harness version 1, this is 2: not re-parsed`.
A header without a version, or with one this build never had, as a newer build's, does not verify: `recorded with harness version 2, which this build never had: it is at version 1`.
Every model command in the replay must be in a transcript line, but those of the round an aborted match stopped in, as the match can stop between issuing a decision and writing its line.
A replay on its own is checked alone, and `verify` says so; `result.json` is not checked.
It exits with 0 when the replay reproduces the match, and with 1 and the first difference on stderr when it does not.
A replay recorded under other rules (its header's `rules_version`, bumped with every change to how a match plays out) cannot reproduce the match, and `verify` says so before playing anything: `recorded with rules version 2, this engine is 3`.

```console
$ uv run moba-env verify runs/stub/replay.jsonl
runs/stub/replay.jsonl: ok, 26276 ticks (21:53) reproduced, 2629 snapshots checked, 1645 transcript lines checked
```

### From Python

The command line is a thin layer over the package: `parse_config` or `load_config` reads a config, `run_match` plays it, `FileRecorder` writes the files above, and `verify_replay` checks a replay.

```python
import asyncio
from pathlib import Path

from moba_env.llm.config import parse_config
from moba_env.llm.record import FileRecorder
from moba_env.llm.runner import run_match
from moba_env.replay import verify_replay

config = parse_config("""
seed = 1
max_game_secs = 300

[teams.blue]
kind = "stub"
response = '{"standing_order": {"type": "push", "lane": "mid"}}'

[teams.red]
kind = "bot"
""")
result = asyncio.run(run_match(config, recorder=FileRecorder(Path("runs/python"))))
print(result["winner"], result["end_reason"], result["seats"][0]["decisions"])
report = verify_replay(Path("runs/python/replay.jsonl"))
assert report.ok, report.mismatches
```

## Validation still to run

Spec section 10 lists what must hold for the environment to be useful as a benchmark.
The scripted bots already show two of them, measured with `moba stats --games 400` above:

- Bot games end by core destruction in most seeds, in roughly 20 to 35 minutes: 97.5% do, with a median of 29.1 minutes.
- Both sides win about equally: Blue wins 52.8% of them.

The other two need matches between models, and are still to run:

- Stronger models beat weaker ones more often than not, across side swaps: play each pairing on both sides of the map, as [above](#both-sides-of-the-map), over several seeds.
- Disabling chat lowers the win rate against the same opponent by a measurable margin: play the same pairings with `chat = false` on one team.
  If it does not, the game needs more information spread across roles before results are published.

A series runner with side swaps and ratings is milestone 3; until then each match is one `moba-env run`.

## Rules in brief

Spec section 6 has the full rules; this is the outline.

- Ten seats, Blue then Red: top, jungle, mid, bot, support.
  Seat decides role and champion, and v1 is a mirror match: Gravel (top bruiser), Thorn (jungle skirmisher), Vesper (mid mage), Quill (bot marksman), and Mender (support).
- The game runs at 20 ticks per second on a 12,000 by 12,000 map, with a 40-minute cap decided by structures destroyed, then team gold.
- Each lane has an outer, inner, and base tower and a barracks per team; two core towers guard each core, and destroying the enemy core wins.
- Minion waves spawn every 30 seconds; each team's jungle has two buff camps and four small camps.
- Two epic monsters sit on the river: Ember gives permanent damage stacks, and Titan gives a 3-minute blessing that makes the team and its minions much stronger.
- Champions earn gold and experience, reach level 18, learn four abilities with ranks, and buy from 34 equipment items plus potions and sentry wards in their fountain or while dead. Upgrades consume matching parts at full value.
- Fog of war follows sight radii, walls, bushes, and wards; structures and objective timers are always visible.
- Every number lives in one versioned `Balance` value (`crates/moba-core/src/balance.rs`), and every match result records the balance version it was played on.

## Balance workflow

The spec (section 6.13) sets pacing targets instead of picking numbers one at a time: game length, levels and gold over time, time to the first big item, duel and in-game time-to-kill, first tower, and how often the early gold leader loses.
Balance changes follow a loop.

1. Measure: `moba stats --games 400` plays seeds 1 to 400 and prints every metric against its target; `--seed-start 401 --games 80` gives a held-out check on seeds the numbers were not tuned against.
2. Fix behaviour first: when a miss comes from bots playing badly (for example games stalling because nobody pushes), fix the bot and add a regression test.
3. Derive numbers on paper from the targets, then let `moba tune` search the economy, growth, and structure knobs.
4. Edit the defaults in `crates/moba-core/src/balance.rs`, measure again, and record the round in `docs/balance-log.md`.
5. Bump `Balance.version` once per released balance, so results from different balances are never mixed.

The ignored test `bot_games_hit_targets` holds the defaults to every target.
