# Milestone 2: Python and Language-Model Harness Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Language models behind any OpenAI-compatible endpoint play full 5v5 matches of moba-env through a Python harness that records results, transcripts, and verifiable replays, on an engine whose milestone 1 backlog is closed.

**Architecture:** Tasks 1 to 6 finish the Rust engine: one-way seed derivation, the hardening and fog fixes the milestone 1 review deferred, a state hash over all simulation state with a golden match hash, the code splits and missing tests, and the pieces the harness needs (bot seats for a subset of seats, ability text generated from `Balance`).
Tasks 7 to 9 add `crates/moba-py`, a PyO3 extension built with maturin that exposes an `Engine` with a plain-dict wire format, and `MobaEnv`, a multi-agent reset/step API over it.
Tasks 10 to 15 build the harness in `python/moba_env/llm`: the decision parser, observation text and prompts, the OpenAI-compatible adapter, the match runner, match outputs with replay verification, and the command line; Task 16 plays the first real match.

**Tech Stack:** Rust 1.94 (edition 2024, `rust-version` 1.88), PyO3 0.30 with `abi3-py311`, serde 1 and pythonize 0.30 (in `moba-py` only), maturin 1.x through uv, Python 3.11 or newer (3.15 locally), httpx, pytest, ruff, mypy.

**Spec:** `docs/superpowers/specs/2026-12-05-moba-env-design.md`, sections 3, 5, 7, 8, 10, 11, and 12 (milestone 2).
The deferred engine work is listed in `docs/milestone-2-backlog.md`; Tasks 1 to 5 cite its sections.

## Global Constraints

- `moba-core` keeps zero dependencies and no file, network, clock, or thread access; serde and PyO3 live in `moba-py` only.
- Determinism (spec 11): the same seed and the same order stream produce an identical state hash at every tick; no hash-map iteration in game logic; floats use only `+ - * /` and `sqrt` (plus `abs`, `min`, `max`, `floor`, `ceil`, `clamp`).
- Every tunable number is a field of `Balance`; a changed default bumps `Balance.version` and gets a `docs/balance-log.md` entry.
- Fairness: same-tick outcomes never depend on unit id order or issue order, ties go through the stateless `ties` functions, and a mirror match must not favor a side by construction.
- Observation rule: bots and the harness read the game only through `Game::observe` and command it only through `Game::issue_observed`; nothing keys on internal `UnitId`s.
  Recording and replay code may read `Game` directly (it is not an agent), and snapshots use internal ids.
- No observation or standing-order outcome may change when only hidden enemy state changes.
- Pacing (spec 6.13): after any change to game behavior, `cargo test --release -- --ignored --skip bench_` (every target on seeds 1 to 400) passes and `moba stats --seed-start 401 --games 80` is reported; the spec's targets are never edited.
- Spec 8, verbatim: "Output is plain-text JSON matching a schema given in the system prompt: `standing_order`, `actions[]`, optional `chat` (at most 200 characters, team only), optional `notes`. The parser takes the last JSON object in the response. No provider tool-calling."
- Spec 8: "All ten seats decide at the same tick, every `decision_interval` game seconds (default 4.0, configurable); model calls run concurrently." The default per-call timeout is 120 seconds of wall-clock time; latency is recorded per call.
- Spec 2: "Fair comparisons: every model gets the same scaffold, the same observation format, and both sides of the map across a series." Nothing in a prompt depends on which model fills the seat.
- Spec 7.4: sparse reward +1 win, -1 loss, 0 draw at the end; step info exposes per-team gold, experience, kills, structures, and epic objectives.
- Outputs per match (spec 8): `result.json`, `replay.jsonl` (header with config, seed, and map version; state snapshots every 10 ticks; every event), `transcripts/`.
- Nothing in `moba-py` may panic on any Python input: bad input raises `ValueError` (or `TypeError` for wrong types).
- Rust checks before every commit: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`.
  Python checks before every commit that touches Python: `uv run ruff check python && uv run ruff format --check python && uv run mypy && uv run pytest python/tests -q`.
- Commit after every step that leaves the checks green (the user asked for as many commits as possible), with conventional prefixes (`feat:`, `fix:`, `test:`, `refactor:`, `docs:`, `chore:`, `balance:`), no co-author trailers, and push to `origin main` after every commit; confirm `git status -sb` shows no ahead count.
- No em dash characters anywhere; Markdown docs put each sentence on its own line.

## Review Focus

1. Model output shapes: reasoning text with JSON-looking fragments, fenced code blocks, several objects, output cut off at the token cap, and empty content beside reasoning text.
   The last complete JSON object wins; anything else is an invalid decision, never an exception.
   Tests: Task 10 (`last_object_wins_over_earlier_examples`, `object_inside_code_fence`, `truncated_json_is_invalid_decision`), Task 12 (`null_content_with_reasoning_is_empty_text`).
2. A missing API key variable, a wrong model id, or an unreachable endpoint.
   The match fails before its first tick with a message naming the seat and the problem, not half an hour in.
   Tests: Task 12 (`missing_api_key_env_raises_config_error`), Task 13 (`preflight_failure_aborts_before_start`).
3. Bad input from Python into the engine: seat 10 or -1, an unknown command type, extra fields, non-finite numbers, wrong types.
   Each raises `ValueError` or `TypeError` naming the problem; none panics.
   Tests: Task 7 (`bad_bot_seat_raises`), Task 8 (`bad_seat_raises_value_error`, `malformed_commands_raise`, `non_finite_point_raises`).
4. A match stopped midway (Ctrl-C, a crash, a provider outage).
   Every file written so far parses, `result.json` says `aborted`, and the replay up to that point still verifies.
   Test: Task 14 (`aborted_match_leaves_valid_files`).
5. Free-form names from models: landmarks, items, camps, and roles in any case or spacing, and names that do not exist.
   Known names resolve case-insensitively; an unknown name rejects that one element with a reason the model reads on its next turn.
   Tests: Task 10 (`landmark_names_resolve_case_insensitively`, `unknown_landmark_is_element_error`), Task 13 (`element_errors_fed_back_next_turn`).

## File Structure

```
Cargo.toml                          workspace: add crates/moba-py
pyproject.toml, uv.lock             maturin build backend, Python deps, tool config
.github/workflows/ci.yml            add a python job
crates/moba-core/src/
  sha256.rs                         SHA-256 for seed derivation (Task 1)
  rng.rs                            derive_seed (Task 1)
  kit_text.rs                       ability and summoner text from Balance (Task 6)
  controller/, abilities/, bots/    splits (Task 4)
crates/moba-core/tests/full_game.rs golden match hash (Task 3)
crates/moba-py/src/
  lib.rs                            module `moba_env._core`
  engine.rs                         Engine pyclass
  wire.rs                           serde mirror types and conversions
python/moba_env/
  __init__.py, _core.pyi, py.typed
  env.py                            MobaEnv
  catalog.py                        Catalog lookups
  replay.py                         verify_replay
  __main__.py                       CLI: run, verify
  llm/actions.py                    ACTION_FORMAT, extract_last_json_object, parse_decision
  llm/render.py                     render_observation
  llm/prompt.py                     system_prompt, user_message
  llm/adapter.py                    Completion, Adapter, OpenAICompatibleAdapter, StubAdapter
  llm/config.py                     MatchConfig, load_config
  llm/runner.py                     run_match
  llm/record.py                     FileRecorder
python/tests/                       pytest suites and golden files
matches/                            example match configs
```

---

### Task 1: Seed derivation and tie salts

**Files:**
- Create: `crates/moba-core/src/sha256.rs`
- Modify: `rng.rs`, `obs_id.rs`, `ties.rs`, `bots/mod.rs`, `lib.rs`, `docs/balance-log.md` (only if retuned)

**Interfaces:**
- Produces:
  - `pub(crate) fn sha256(data: &[u8]) -> [u8; 32]` in `sha256.rs`.
  - `pub fn derive_seed(seed: u64, domain: &str) -> u64` in `rng.rs`: the first 8 bytes, little-endian, of SHA-256 over `domain` bytes, one `0x00` byte, then `seed` little-endian.
  - Domains, exactly: `"moba/obs-id/blue"`, `"moba/obs-id/red"`, `"moba/ties"`, and `"moba/bot/<seat>"` with the seat number in decimal (`"moba/bot/0"` to `"moba/bot/9"`).
    `obs_id` round keys, `ties::pick`, and each `ScriptedBot`'s `Rng` key on their derived seed instead of `config.seed`.
- Rulings: game seeds are not secret once a match is over (replays publish them so anyone can reproduce the match), and no observation ever shows the seed.
  The derivation is one-way so a leaked per-purpose key reveals neither the seed nor the other keys.

- [ ] **Step 1: Write failing tests**

`sha256_known_answers`: `""` gives `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855`, `"abc"` gives `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`, and the 56-byte `"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"` gives `248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1`.
`derive_seed_separates_domains` (same seed, two domains, different keys; same inputs, same key).
`derive_seed_known_answer`: `derive_seed(1, "moba/ties")` is `0x95f4_4ea8_dd7b_ecc3` (computed with Python's `hashlib` over the bytes above).
`same_site_ties_on_one_tick_are_independent`: two `ties::pick` calls at the same site and tick with different context units are not forced to the same answer (the backlog's "Seeds and randomness" bullet on correlated same-site ties); add the context unit's observable key to the hash salt.

- [ ] **Step 2: Run them; expect failures.**
- [ ] **Step 3: Implement SHA-256, `derive_seed`, the three call sites, and the tie salt; reword the `ties.rs` module doc so it no longer claims units with equal observable keys are indistinguishable to an observer (it says they are ordered alike).**
- [ ] **Step 4: Full Rust check passes; commit `feat: one-way per-purpose seed derivation` and push.**
- [ ] **Step 5: Re-verify pacing.**
  Every bot game changes, so run the 80-seed gate and the held-out 40.
  On a miss, find the cause the way `docs/balance-log.md` rounds 1 to 5 did (behavior first, numbers second), bump `Balance.version` to 5 if a default changes, log the round, and commit with `balance:`.
  Update the `run` and `stats` outputs in `README.md` to the new numbers.

---

### Task 2: Engine hardening and fog fixes

**Files:**
- Modify: whichever of `controller.rs`, `map/grid.rs`, `map/path.rs`, `math.rs`, `economy.rs`, `bots/*.rs`, `obs_id.rs`, `observe.rs`, `effects.rs`, `jungle.rs`, `map/mod.rs`, and `map/standard.rs` the items below touch, with tests next to the code.

**Interfaces:**
- Produces: `MapData::landmark(name)` also resolves the alias `"mid lane"` to `"map center"` (a `pub const LANDMARK_ALIASES: [(&str, &str); 1]` in `map/mod.rs`, which the catalog in Task 8 exposes).

Fix each item below from `docs/milestone-2-backlog.md`, one commit per item, each starting with a failing test that reproduces it through public engine calls (a game set up with `GameConfig::sandbox` or a bot match, not a direct call into a private helper, where the behavior can be reached that way).

"Fairness and fog":
- `AttackUnit` ends its order one tick early when the target left sight during its death tick: the order ends only after a full second out of sight.
- The observation-id mapping binds `UnitId` fields explicitly instead of `{ .. }` patterns.
- `TeamIds::view` gets a `debug_assert` for a never-seen id.
- The fog-equality test compares observations every game second, not at one instant.

"Rules and engine hardening":
- A straight-line chase that loses line of sight paths at once instead of idling under the repath throttle.
- `first_blocked` clamps `t` to 1.0, and `path.rs` uses the grid's bounds check (`cell_open_signed`) instead of its own copy.
- `clamp_length` stays finite for coordinates up to `f32::MAX`.
- Kill credit for a non-champion kill with several sources goes through `ties::pick` over the sources' observable keys instead of `sources.first()`.
- Recall's `draw_thresholds` run when a recall completes, and a bot's objective call is dropped when the objective dies.
- `can_come` counts an ally only when it stands within the gather radius, or has the join HP and could walk to the pit (straight-line distance over its champion's base move speed from `Balance`) before the call lapses.
  Allies' orders and recall state are private, so the bot judges only from what its observation shows.
- `Retreat` heads for the nearest standing allied tower that is closer to the allied fountain than the champion is, and to the fountain when there is none.
- Camp buffs and the Titan blessing are removed when the champion dies.
- `landmark("mid lane")` resolves through the alias above.

Rulings, recorded in the backlog file by moving each bullet under a new "Closed in milestone 2" heading, or under "Kept, with reason":
- `nearest_walkable`'s mirror-line tie stays as it is: no caller on the standard map reaches it.
- Two units alike in position, kind, and team falling back to unit order stays: it needs two such units on the same exact point.
- No global path budget: the engine is inside its 2-second target, and a budget shared by both teams' minions would make one side's paths wait on the other's by unit order.
- The Titan call level of 11 is a tunable and changes only if pacing needs it.

- [ ] **Step 1: For each item: failing test, fix, full Rust check, commit (`fix:` with the backlog bullet's gist), push.**
- [ ] **Step 2: Re-verify pacing as in Task 1 Step 5; retune with a `balance:` commit if a target misses.**
- [ ] **Step 3: Update the backlog file and commit `docs: close milestone 2 hardening items`.**

---

### Task 3: Full state hash, known-answer vectors, golden match hash

**Files:**
- Modify: `game.rs` (`state_hash`), `hash.rs`, `rng.rs`, `obs_id.rs`, `crates/moba-core/tests/full_game.rs`, `docs/milestone-2-backlog.md`

**Interfaces:**
- Produces:
  - `Game::state_hash` covers all simulation state: everything it covers now plus every item the backlog's "Determinism, hashing, and replay" section lists (projectiles, zones, dashes, pending casts and hits, attack state, status contents, ability ranks and cooldowns, jungle timers and Ember stacks, monster leash state, minion waypoint and aggro state, team state, the outcome, tower ramp and respawn timers), pings, the event count, and each team's sightings.
    An item slot hashes its id and stack count as separate words.
  - `pub const GOLDEN_SEED1_HASH: u64` in `tests/full_game.rs`: the final `state_hash` of `run_bot_match(GameConfig { seed: 1, ..Default::default() }, 10)`.
- Ruling: the golden hash changes only with a deliberate rule or balance change; the commit that changes it says why, and a balance change also gets its log entry.

- [ ] **Step 1: Write failing tests**

`state_hash_sees_every_field`: one test per newly covered field group, each changing only that state on a cloned `Game` and asserting the hash changes.
`item_slot_hash_has_no_collisions` (id 0 with count 16 versus id 1 with count 0).
Known-answer vectors: `splitmix64_known_answers` (the first three outputs of `Rng::new(0)` and of `Rng::new(1)`), `fnv1a_known_answers` (FNV-1a 64 of `""` is `0xcbf29ce484222325`, of `"a"` is `0xaf63dc4c8601ec8c`, through `StateHasher` fed bytes), `obs_id_permutation_known_answers` (the observed ids of the first five sighting indices for each team under seed 1).
`golden_full_match_hash` (`#[ignore]`, release only, so the CI release step runs it on Linux): asserts the final hash equals `GOLDEN_SEED1_HASH`.

- [ ] **Step 2: Run them; expect failures.**
- [ ] **Step 3: Widen the hash, pin the vectors and the golden constant; confirm the golden test passes on macOS locally and in Linux CI (a mismatch between them is a determinism bug to fix, not a constant to change).**
- [ ] **Step 4: Full check plus `cargo test --release -- --ignored --skip bench_`; commit `feat: state hash over all simulation state with golden match hash`; push; confirm CI is green with `gh run watch`.**
- [ ] **Step 5: Move the closed bullets in the backlog file; commit `docs: close milestone 2 hashing items`.**

---

### Task 4: Code structure splits

**Files:**
- Create: `controller/mod.rs` and `controller/farm.rs` (from `controller.rs`), `abilities/mod.rs` and `abilities/summoners.rs` (from `abilities.rs`), `bots/shop.rs`, `bots/driver.rs`, `bots/tests.rs` (from `bots/mod.rs`)
- Modify: `metrics.rs`, `tests/full_game.rs`, `crates/moba-cli/src/stats.rs`, `crates/moba-cli/src/render.rs`, `testkit.rs`, `unit.rs`, the vision test helper

Every bullet of the backlog's "Code structure" section, one commit each (`refactor:`).
Decisions the bullets leave open:
- The repeated controller blocks become helpers named for what they do (`stop_and_hold`, `target_or_nearest`, `is_visible_enemy_minion`).
- Duel assembly moves to `pub fn run_duel(balance: &Balance, champ: ChampionKind, level: u8) -> f32` in `metrics.rs`, used by the test and the CLI.
- `TARGETS` rows get a `pub enum Metric` key, and `measurements` matches on it instead of indices.
- `Effect::HealOneOf` takes a non-empty candidate type, or returns no effect on an empty list; pick one and test it.
- `MonsterKind::ALL` is removed; `testkit::spawn_monster` documents that it runs monster AI and how to avoid the reset.
- `jungler::call` is renamed so it shadows nothing.

- [ ] **Step 1: For each bullet: refactor, full Rust check, and `cargo test --release golden_full_match_hash -- --ignored` (the hash must not change: these are pure refactors), commit, push.**
- [ ] **Step 2: Move the closed bullets in the backlog file; commit `docs: close milestone 2 structure items`.**

---

### Task 5: Engine test backlog

**Files:**
- Modify: test modules next to the code each test exercises, `docs/milestone-2-backlog.md`

Every bullet of the backlog's "Tests to add" section, as tests named for the behavior they pin, grouped into one commit per bullet (`test:`).
A test that exposes a bug is the reproduction: fix the bug in its own `fix:` commit, re-run the golden hash, and if the hash changes, update the constant in that commit and say why.
Rename `bots_spend_gold_by_10min` to match what it checks, and correct the reject-rate test's doc comment to the measured 70 to 128 commands.

- [ ] **Step 1: Tests per bullet, commits, pushes.**
- [ ] **Step 2: Pacing re-verified if any `fix:` changed behavior.**
- [ ] **Step 3: Move the closed bullets; commit `docs: close milestone 2 test items`.**

---

### Task 6: Harness support in the core

**Files:**
- Create: `crates/moba-core/src/kit_text.rs`
- Modify: `bots/driver.rs` (or wherever Task 4 put `BotSeats`), `map/mod.rs`, `lib.rs`

**Interfaces:**
- Produces:
  - `pub struct BotSeats` (now public) with `pub fn for_seats(game: &Game, decide_every_ticks: u32, seats: &[Seat]) -> BotSeats` (seats not listed are left to the caller) and `pub fn decide(&mut self, game: &mut Game) -> Vec<(Seat, Command, Result<(), Reject>)>`, returning what the due bots issued, in issue order.
    `BotSeats::new(game, every)` stays and equals `for_seats` with all ten seats.
  - `abilities::Summoner` becomes `pub` (it is `pub(crate)` today) so `summoner_text` can take it.
  - `pub fn ability_text(balance: &Balance, kind: ChampionKind, slot: Slot) -> String` and `pub fn summoner_text(balance: &Balance, summoner: Summoner) -> String` in `kit_text.rs`.
    Text names the ability, its targeting in plain words, its range, its cooldown and mana per rank, and what it does with its numbers per rank, all read from the `Balance` passed in.
    Example shape (numbers illustrative): `Shatter Strike (Q): enemy unit within 175. Cooldown 8/7.5/7/6.5/6 s, mana 30. Deals 70/110/150/190/230 (+0.8 bonus AD) physical damage and slows by 30% for 1.5 s.`
  - `pub const MAP_VERSION: u32 = 1;` in `map/mod.rs`, bumped whenever the standard map's geometry, landmarks, or camps change.

- [ ] **Step 1: Write failing tests**

`bot_seats_leave_other_seats_alone` (bots for seats 0 to 4 only; seats 5 to 9 keep `Hold` for a minute of game time).
`bot_seats_for_all_equals_run_bot_match` (driving `for_seats(.., &Seat::ALL)` by hand gives the same final hash as `run_bot_match` for seed 1).
`decide_returns_issued_commands` (the returned list's length equals the change in `issued` counts).
`every_ability_has_text` (all 20 abilities and 3 summoners: non-empty, contains the ability name and its rank 1 cooldown as printed).
`ability_text_follows_balance` (change one ability's damage in a cloned `Balance`; the text changes).
`gravel_q_text_snapshot` (the exact string for Gravel's Q under the default balance).

- [ ] **Step 2: Run them; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full Rust check; commit per piece (`feat: public bot seats for chosen seats`, `feat: ability text generated from balance`, `feat: map version`); push.**

---

### Task 7: moba-py crate, Python package, build and CI

**Files:**
- Create: `crates/moba-py/Cargo.toml`, `crates/moba-py/src/lib.rs`, `crates/moba-py/src/engine.rs`, `pyproject.toml`, `uv.lock`, `.python-version` (`3.15`), `python/moba_env/__init__.py`, `python/moba_env/_core.pyi`, `python/moba_env/py.typed`, `python/tests/test_engine.py`
- Modify: `Cargo.toml` (workspace member), `.gitignore` (`.venv/`, `__pycache__/`, `*.so`, `*.pyd`, `runs/`), `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: Task 6 `BotSeats::for_seats`, `Game`, `run_bot_match`.
- Produces (module `moba_env._core`, re-exported from `moba_env`):
  - `class Engine(seed: int, *, max_game_secs: int = 2400, bot_seats: Sequence[int] = (), bot_decide_every_ticks: int = 10)`.
    Bot seats act inside `advance`: each tick, `BotSeats::decide`, then `Game::tick`, exactly as `run_bot_match_with` does.
  - `Engine.tick: int`, `Engine.game_secs: float`, `Engine.outcome: dict | None` (`{"winner": "blue" | "red" | None, "reason": "core_destroyed" | "time_cap", "tick": int}`).
  - `Engine.advance(ticks: int) -> int`: runs up to `ticks` ticks, stops when the game ends, returns the ticks run.
  - `Engine.state_hash() -> int`.
  - `bot_match_hash(seed: int, decide_every_ticks: int = 10) -> int`: the final hash of the Rust `run_bot_match`.
  - `__version__: str` (the crate version).
- Build: `pyproject.toml` uses the maturin backend with `manifest-path = "crates/moba-py/Cargo.toml"`, `python-source = "python"`, `module-name = "moba_env._core"`; `[tool.uv] cache-keys` lists `pyproject.toml`, `Cargo.toml`, `Cargo.lock`, `crates/**/*.rs`, and `crates/**/Cargo.toml`, so `uv run` rebuilds after a Rust edit.
  Dev dependency group: `pytest`, `ruff`, `mypy`; runtime dependency: `httpx`.
  `[tool.mypy]` is strict over `python/moba_env`; `[tool.ruff]` targets 3.11 with line length 100.
- `cargo test` at the workspace root keeps passing on macOS and Linux with the new crate (keep Rust logic tests in `moba-core`; `moba-py` is tested from Python).
- CI gets a `python` job: `astral-sh/setup-uv`, `uv sync --locked`, then the four Python checks from the Global Constraints.

- [ ] **Step 1: Write failing tests**

`test_all_bot_engine_matches_rust_match`: `Engine(1, bot_seats=range(10))` advanced until `outcome` is set gives `state_hash() == bot_match_hash(1)`.
`test_advance_stops_at_game_over` (further `advance` returns 0).
`test_new_engine_at_tick_zero`.
`bad_bot_seat_raises` (`bot_seats=[10]` and `[-1]` raise `ValueError`).

- [ ] **Step 2: `uv sync && uv run pytest python/tests -q`; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Rust and Python checks pass; commit `feat: moba-py engine binding and Python package`; push; confirm both CI jobs are green.**

---

### Task 8: The Python wire format

**Files:**
- Create: `crates/moba-py/src/wire.rs`, `python/tests/test_wire.py`
- Modify: `crates/moba-py/src/engine.rs`, `python/moba_env/_core.pyi`

**Interfaces:**
- Consumes: `SeatObservation` and its views, `Command`, `Event`, `Game`, `kit_text`, `LANDMARK_ALIASES`, `MAP_VERSION`, `default_level_order`.
- Produces, on `Engine`:
  - `observe(seat: int, since: int = 0) -> dict`, `issue(seat: int, command: dict, *, source: str = "agent") -> str | None` (the reject reason in snake_case, or `None` when accepted), `events(since_index: int = 0) -> list[dict]` (`{"tick", "event"}`), `drain_command_log() -> list[dict]` (`{"tick", "seat", "source", "command", "result"}` for every command issued since the last drain, bots' included with `source` `"bot"`, in issue order), `catalog() -> dict`, `snapshot() -> dict`, `team_stats() -> list[dict]`, `seat_stats() -> list[dict]`.
- Wire rule for observations, events, and outcomes: the Rust view structs field for field, keys as the Rust field names; `Vec2` is `[x, y]`; `Seat` is an int; `Team` is `"blue"`/`"red"`; field-less enums are snake_case strings; data-carrying enums are objects with `"type"` set to the snake_case variant name, with struct-variant fields kept and tuple-variant payloads named for their meaning (`Slow` and `Shield` get `amount`; `Mods`, `HasteBuff`, `TitanBlessing` get `mods`); `Slot` is `"Q"`, `"W"`, `"E"`, `"R"`; per-slot arrays (`ranks`, `cooldowns_secs`) stay lists in Q, W, E, R order; items are `null` or `{"item": "<snake_case ItemId>", "count": n}`; champions are snake_case (`"gravel"`); camps are their landmark names (`"blue haste camp"`); observation unit ids are the team's observed ids.
  The observation adds `"team"` and `"role"` at the top level.
- Command schema (a dict with `"type"`; standing orders and actions share one namespace):
  - Orders: `hold`; `move_to` `{point}`; `attack_unit` `{target, cast: [slots]}` (`cast` optional, default `[]`); `attack_move` `{point}`; `farm` `{lane}`; `push` `{lane}`; `clear_camp` `{camp}`; `take_objective` `{objective: "titan" | "ember"}`; `follow` `{ally: seat}`; `retreat`.
  - Actions: `cast` `{ability, unit?}` or `{ability, point?}` (at most one of the two); `flash` `{point}`; `smite` `{target}`; `heal`; `recall`; `buy` `{item}`; `sell` `{item}`; `use_potion`; `level_up` `{ability}`; `place_ward` `{point, kind: "stealth" | "sentry"}`; `ping` `{point, kind: "danger" | "on_my_way" | "assist" | "objective"}`.
  - `point` is `[x, y]` of finite numbers; `lane` is `"top" | "mid" | "bot"`; unknown keys, missing keys, and wrong types raise.
- `catalog()`: `balance_version`, `map_version`, `ticks_per_sec`, `map_size`, `seats` (seat, team, role, champion), `landmarks` (name, pos), `landmark_aliases` (alias to name), `camps` (name, kind, side, pos), `objectives` (name, pos), `fountains`, `champions` (per champion: name, role, ranged, base and growth stats, `level_order` as 18 slots, `abilities` as slot, name, targeting, range, cooldown, mana, text, and `summoner`), `summoners` (flash, smite, heal: text and cooldown), `items` (id, name, cost, max_stack, mods).
- `snapshot()`: omniscient state for replays, using internal ids: `tick`, `game_secs`, `hash`, `units` (id, kind, team, pos, hp, max_hp, alive, plus `seat`, `champion`, `level` for champions, `minion` and `lane` for minions, `monster` for monsters, `structure` for structures, `ward` and `owner` for wards), `teams` (the `team_stats` pair), `objectives`.
  Positions and HP are rounded to 0.1 to keep replays small.
- `team_stats()`: per team `gold_earned`, `xp` (sum over its champions), `kills`, `structures_destroyed`, `ember_stacks`, `titans` (Titan kills from the event log).
  `seat_stats()`: per seat the `ChampionLog` fields plus `objectives` (epic objective kills credited to the seat), `issued`, and `rejected`.

- [ ] **Step 1: Write failing tests**

`observe_has_documented_keys` (top-level and `me` keys exactly as the wire rule gives).
`observed_ids_round_trip` (attack an enemy minion by the id `observe` shows: accepted; the engine's state reflects the order).
`every_command_type_parses` (one valid dict per command type: `issue` returns `None` or a reject string, never raises).
`bad_seat_raises_value_error` (`observe` and `issue` with 10 and -1).
`malformed_commands_raise` (unknown type, missing key, extra key, `cast` with both `unit` and `point`, wrong type for `lane`).
`non_finite_point_raises` (`nan` and `inf`).
`rejects_are_snake_case` (buying with no gold gives `"not_enough_gold"`).
`command_log_includes_bots` (bot seats' entries have `source` `"bot"`).
`catalog_lists_everything` (20 abilities with non-empty text, 17 items, every camp, `"mid lane"` alias).
`snapshot_hash_matches_state_hash`.
`events_since_index` (only events after the index).

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement, updating `_core.pyi` to match.** - [ ] **Step 4: Checks pass; commit per method group; push.**

---

### Task 9: MobaEnv

**Files:**
- Create: `python/moba_env/env.py`, `python/tests/test_env.py`
- Modify: `python/moba_env/__init__.py`

**Interfaces:**
- Consumes: Task 8 `Engine`.
- Produces: `class MobaEnv(*, max_game_secs: int = 2400, bot_seats: Iterable[int] = (), bot_decide_every_ticks: int = 10)`:
  - `agents: list[int]`: the seats not run by bots, ascending.
  - `reset(seed: int) -> dict[int, dict]`: a new engine; the first observation per agent seat.
  - `step(commands: Mapping[int, Sequence[dict]], ticks: int = 1) -> tuple[obs, rewards, terminations, truncations, infos]`, each a dict keyed by agent seat (the PettingZoo parallel shape, without depending on PettingZoo).
    Issues each seat's commands in seat order, then advances `ticks` (stopping at game over); observations carry announcements and pings since the previous step; rewards are 0 until the end, then +1, -1, or 0; terminations are all `True` at the end; truncations are always `False` (the time cap is a rule with a tiebreak, not a truncation).
    `infos[seat]` is `{"rejects": [(index, reason)], "team": team_stats entry for the seat's team, "enemy": the other team's entry, "events": events this step}`.
  - `engine: Engine` property.
  - Commands for a seat that is not an agent raise `ValueError`; `step` after the end, or before `reset`, raises `RuntimeError`.

- [ ] **Step 1: Write failing tests**

`reset_returns_agent_observations`, `bots_fill_other_seats`, `step_rewards_at_end_only` (all-bot except seat 0 holding, run to the end: one terminal step with +1/-1 by the outcome, all earlier rewards 0), `rejects_reported_in_info`, `info_has_team_components`, `step_after_end_raises`, `command_for_bot_seat_raises`, `same_seed_same_commands_same_hash`.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Checks pass; commit `feat: MobaEnv multi-agent reset and step`; push.**

---

### Task 10: Catalog and the decision parser

**Files:**
- Create: `python/moba_env/catalog.py`, `python/moba_env/llm/__init__.py`, `python/moba_env/llm/actions.py`, `python/tests/test_actions.py`

**Interfaces:**
- Consumes: Task 8 `catalog()` dict and the command schema.
- Produces:
  - `class Catalog(raw: dict)`: `landmark(name: str) -> tuple[float, float] | None` (case-insensitive; runs of spaces, `_`, and `-` count as one space; aliases resolve), `item(name: str) -> str | None` (accepts the snake_case id or the display name), `camp(name: str) -> str | None`, `seat(seat: int) -> dict`, `seat_of(team: str, role: str) -> int`, `champion(name: str) -> dict`, plus `raw`.
  - `ACTION_FORMAT: str`: the decision format text the system prompt includes, the single source for what the parser accepts.
  - `extract_last_json_object(text: str) -> dict | None`, by this scan: from the start, at each `{` try `json.JSONDecoder().raw_decode(text, i)`; on a dict, record it and resume after its end; otherwise move one character on.
    The last recorded dict wins, so an example in reasoning text loses to the final answer and a nested object is never mistaken for the top level.
  - `@dataclass(frozen=True) class Decision`: `valid: bool`, `failure: str | None`, `standing_order: dict | None`, `actions: list[dict]`, `chat: str | None`, `chat_truncated: bool`, `notes: str | None`, `errors: list[str]`.
  - `parse_decision(text: str | None, seat: int, catalog: Catalog) -> Decision`.
- The decision format (what `ACTION_FORMAT` documents and the parser accepts): a JSON object with optional `standing_order` (one order), optional `actions` (a list), optional `chat` (a string), and optional `notes` (a string); other top-level keys are ignored.
  Orders and actions use the Task 8 command schema with these conveniences, each resolved to the strict wire form: a point may be `[x, y]` or a landmark name; a unit may be an int or `"#12"`; an item may be its id or display name; an ability letter may be any case; `follow` takes an ally seat or an ally role name; `place_ward` defaults `kind` to `"stealth"`.
- Rulings (my calls): `chat` longer than 200 characters is cut to 200 and flagged; `notes` are cut to 2,000 characters; at most 8 actions are taken and the rest become errors; an element that fails to resolve is dropped with an error such as `actions[2]: unknown item "sword"`, and the rest of the decision stands.
  A decision is invalid only when no JSON object can be found (or `text` is `None`); an invalid decision keeps the previous standing order (spec 8).

- [ ] **Step 1: Write failing tests**

`last_object_wins_over_earlier_examples`, `object_inside_code_fence`, `braces_inside_strings_do_not_confuse`, `truncated_json_is_invalid_decision`, `no_json_is_invalid_decision`, `none_text_is_invalid_decision`, `top_level_array_is_invalid_decision`, `landmark_names_resolve_case_insensitively` (`"Blue  Haste-Camp"`), `unknown_landmark_is_element_error`, `alias_resolves` (`"mid lane"`), `unit_as_hash_string`, `item_by_display_name`, `follow_by_role_name_must_be_ally` (an enemy role or own seat is an error), `chat_cut_to_200_and_flagged`, `notes_cut_to_2000`, `ninth_action_dropped_with_error`, `every_format_example_is_accepted_by_engine` (every example in `ACTION_FORMAT`, parsed and issued to a fresh `Engine`, never raises).

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Checks pass; commit `feat: decision parser and catalog lookups`; push.**

---

### Task 11: Observation text and prompts

**Files:**
- Create: `python/moba_env/llm/render.py`, `python/moba_env/llm/prompt.py`, `python/tests/test_prompt.py`, `python/tests/golden/*.txt`

**Interfaces:**
- Consumes: Task 8 observation dicts, Task 10 `Catalog` and `ACTION_FORMAT`.
- Produces:
  - `render_observation(obs: dict, catalog: Catalog) -> str`.
  - `system_prompt(seat: int, catalog: Catalog, *, decision_interval: float, chat_enabled: bool) -> str`: the rules summary, the seat's team, role, and champion, its full kit and summoner text from the catalog, the other champions' kits in brief, the item list with costs, the landmark list with coordinates, the team-chat rules (or that chat is off for this match), and `ACTION_FORMAT`.
  - `@dataclass class HistoryEntry`: `game_secs: float`, `decision: str` (the parsed decision as compact JSON, or the failure), `results: list[str]`.
  - `@dataclass class TurnInput`: `obs: dict`, `notes: str | None`, `history: list[HistoryEntry]`, `results: list[str]` (what happened to the previous decision: accepted or rejected per element with reasons, parse errors, or a timeout), `chat: list[tuple[int, str]]` (seat, message) received since the last decision.
  - `user_message(turn: TurnInput, catalog: Catalog) -> str`.
- Format rules: positions as `(x, y)` rounded to whole units with the nearest landmark; HP and mana as `hp 540/600`; times as `m:ss`; units as `#id`; every champion line names its team, role, seat, and champion; visible enemies and units show their distance from the seat's champion; minions are grouped by lane and team on one line each with their ids and HP; standing structures are listed per team with HP and whether they are vulnerable; allies never show a standing order or notes.
  The text is compact (the spec asks for compact text identical for every model): no blank-line padding, no repeated headers.

- [ ] **Step 1: Write failing tests**

`system_prompt_matches_golden` (seat 0 and seat 7), `observation_matches_golden` (seed 1, all-bot engine: seat 0 at 1:30 and seat 7 at 10:00), `user_message_matches_golden` (with notes, two history entries, results, and chat), `render_is_deterministic`, `allies_show_no_order`, `prompt_identical_for_any_model` (the prompt functions take no model argument, and the system prompts of seat 0 and seat 5 differ only in the team-specific words).
Golden files are rewritten when `UPDATE_GOLDEN=1` is set; review every golden diff by reading it.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement; read each golden file as a model would and cut anything that does not help a decision.** - [ ] **Step 4: Checks pass; commit `feat: observation text and prompts`; push.**

---

### Task 12: Model adapters

**Files:**
- Create: `python/moba_env/llm/errors.py` (`class ConfigError(Exception)`, `class PreflightError(Exception)`), `python/moba_env/llm/adapter.py`, `python/tests/test_adapter.py`

**Interfaces:**
- Produces:
  - `@dataclass class Completion`: `text: str | None`, `reasoning: str | None`, `latency_s: float`, `prompt_tokens: int | None`, `completion_tokens: int | None`, `reasoning_tokens: int | None`, `error: str | None`, `timed_out: bool`, `attempts: int`.
  - `class Adapter(Protocol)`: `async def complete(self, messages: list[dict[str, str]]) -> Completion`.
  - `class OpenAICompatibleAdapter(*, base_url: str, model: str, api_key_env: str | None, temperature: float | None = None, max_tokens: int | None = None, timeout_s: float = 120.0, retries: int = 4, extra: Mapping[str, object] | None = None, transport: httpx.AsyncBaseTransport | None = None, sleep: Callable[[float], Awaitable[None]] = asyncio.sleep)`.
    POSTs `{base_url}/chat/completions` with `model`, `messages`, `temperature` and `max_tokens` when set, then `extra` merged last; sends `Authorization: Bearer <key>` when `api_key_env` is set.
    `api_key_env` naming an unset variable raises `ConfigError` in the constructor.
    Text is `choices[0].message.content` (a list of parts is joined); reasoning is `message.reasoning_content` or `message.reasoning`; tokens come from `usage` and `usage.completion_tokens_details.reasoning_tokens`.
  - `class StubAdapter(responses: str | Sequence[str] | Callable[[list[dict[str, str]]], str | Awaitable[str]])`: a fixed reply, replies in turn (the last repeats), or a function of the messages.
- Rulings (my calls): a timeout is not retried (the game is paused, so a retry could double a 120-second wait) and is reported as `timed_out`; HTTP 429, 5xx, and connection errors are retried up to `retries` times with backoff of 1, 2, 4, 8 seconds, or the `Retry-After` header capped at 60 seconds; other 4xx responses, an HTTP 200 body with `error`, or no `choices` give a `Completion` with `error` set.
  `complete` never raises for anything the provider does.

- [ ] **Step 1: Write failing tests (all through `httpx.MockTransport`, with an instant `sleep`)**

`success_parses_text_usage_latency`, `retries_429_then_succeeds`, `honors_retry_after`, `gives_up_after_retries`, `timeout_is_reported_not_raised`, `http_200_error_body_is_error`, `no_choices_is_error`, `null_content_with_reasoning_is_empty_text`, `content_parts_joined`, `extra_merged_last`, `bearer_header_sent`, `missing_api_key_env_raises_config_error`, `stub_cycles_and_repeats_last`.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Checks pass; commit `feat: OpenAI-compatible and stub adapters`; push.**

---

### Task 13: Match config and runner

**Files:**
- Create: `python/moba_env/llm/config.py`, `python/moba_env/llm/runner.py`, `python/tests/test_config.py`, `python/tests/test_runner.py`

**Interfaces:**
- Consumes: Tasks 8, 10, 11, 12.
- Produces:
  - `ConfigError` and `PreflightError` come from Task 12's `errors.py`.
  - `@dataclass class SeatConfig`: `kind: Literal["llm", "bot", "stub"]`, `label: str`, `base_url`, `model`, `api_key_env`, `temperature`, `max_tokens`, `timeout_s` (120.0), `retries` (4), `extra` (dict), `input_price_per_mtok`, `output_price_per_mtok` (USD, optional), `response` (stub reply).
  - `@dataclass class MatchConfig`: `seed: int`, `decision_interval: float = 4.0`, `max_game_secs: int = 2400`, `history_decisions: int = 3`, `auto_level: bool = True`, `bot_decide_every_ticks: int = 10`, `chat: dict[str, bool]` (per team, default `True`), `seats: list[SeatConfig]` (10, in seat order), `source_text: str` (the TOML as read).
  - `load_config(path: Path) -> MatchConfig`; `parse_config(text: str) -> MatchConfig`.
  - `class Recorder(Protocol)` with `start(config, catalog, engine)`, `commands(entries)`, `events(entries)`, `snapshot(snap)`, `call(seat, record)`, `finish(result)`, `abort(reason)`, and `NullRecorder`.
  - `async def run_match(config: MatchConfig, *, recorder: Recorder | None = None, adapters: Mapping[int, Adapter] | None = None, preflight: bool = True) -> dict`: plays the match and returns the result dict that Task 14 writes as `result.json`.
- TOML format:

```toml
seed = 7
decision_interval = 4.0     # game seconds; times 20 must be a whole number of ticks
max_game_secs = 2400

[teams.blue]
kind = "llm"
base_url = "https://openrouter.ai/api/v1"
model = "qwen/qwen3-235b-a22b-2507"
api_key_env = "OPENROUTER_API_KEY"
max_tokens = 4000
chat = true                 # team chat on for this team

[teams.blue.roles.support]  # optional per-role override of any seat key
kind = "bot"

[teams.red]
kind = "bot"
```

  `label` defaults to the model, or `"bot"`, or `"stub"`; unknown keys and missing required keys raise `ConfigError` naming the key path.
- Runner loop:
  - Decision rounds start at tick 0 and repeat every `decision_interval * 20` ticks until the outcome is set.
  - In a round, every LLM and stub seat observes (with `since` set to its previous round's tick), builds its user message, and all calls run concurrently with `asyncio.gather`.
  - Then, in seat order, each seat's decision is issued: the standing order, the actions in order, then (with `auto_level`) unspent skill points are spent by the champion's `level_order` (the first slot in that order whose `level_up` is accepted, repeated), issued with `source="auto_level"`.
  - Invalid decisions, timeouts, and adapter errors issue nothing from the model (the previous standing order stays) and are counted.
  - Each seat's chat goes to its four teammates' next round when its team has chat on, and is dropped otherwise.
  - The engine then advances in 10-tick steps to the next round, handing each step's snapshot, drained command log, and new events to the recorder.
  - Every model call is passed to `recorder.call` with the user message, the completion, the parsed decision, and the issue results.
  - On any exception (including `KeyboardInterrupt` and `asyncio.CancelledError`), `recorder.abort(reason)` runs with an aborted result, then the exception propagates.
- Preflight (unless disabled, and only for seats without an injected adapter): every `api_key_env` is set, and one request per distinct (base URL, model, key variable) answers with HTTP 200 (`max_tokens` 16, any content).
  A failure raises `PreflightError` naming the seats and the problem before the engine is created.
- Result dict: `winner`, `end_reason` (`core_destroyed`, `time_cap`, or `aborted`), `duration_secs`, `seed`, `balance_version`, `map_version`, `config` (the TOML text), `teams` (final `team_stats`), and `seats`, each with seat, team, role, champion, label, kind, the `seat_stats` fields, `decisions`, `invalid_decisions`, `invalid_decision_rate`, `timeouts`, `adapter_errors`, `rejects` (from the model's own commands), `chat_messages`, `prompt_tokens`, `completion_tokens`, `reasoning_tokens`, `cost_usd` (`null` without prices), `latency_s_mean`, and `latency_s_p95`.

- [ ] **Step 1: Write failing tests (stub adapters; short caps such as `max_game_secs = 60` keep them fast)**

Config: `parses_team_tables_and_role_overrides`, `unknown_key_raises_with_path`, `decision_interval_must_be_whole_ticks`, `ten_seats_in_seat_order`.
Runner: `stub_match_runs_to_time_cap` (15 decisions per seat in 60 s), `chat_reaches_teammates_next_round_only` (seat 1's second user message has seat 0's chat; no Red seat ever sees it), `chat_off_team_delivers_nothing`, `invalid_output_keeps_order_and_counts`, `timeouts_counted`, `element_errors_fed_back_next_turn`, `auto_level_spends_points`, `bot_and_llm_seats_mix`, `adapters_called_concurrently` (ten stubs that each wait 0.2 s finish a round in under 1 s), `preflight_failure_aborts_before_start`, `stub_match_is_deterministic` (two runs, same final hash).

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Checks pass; commit config and runner separately; push.**

---

### Task 14: Match outputs and replay verification

**Files:**
- Create: `python/moba_env/llm/record.py`, `python/moba_env/replay.py`, `python/tests/test_record.py`

**Interfaces:**
- Consumes: Task 13 `Recorder`, `run_match`, result dict.
- Produces:
  - `class FileRecorder(out_dir: Path)`: creates the directory (refusing a non-empty one) and writes `config.toml` (the source text), `result.json` (at finish or abort), `replay.jsonl`, `transcripts/seat-<n>.system.txt` (the seat's system prompt), and `transcripts/seat-<n>.jsonl` (one line per call: tick, game time, user message, response text, reasoning, usage, latency, attempts, error or timeout, parsed decision, issue results).
    Every line is flushed as written.
  - `replay.jsonl` lines, each a JSON object with a `type`:
    `header` (`format: 1`, `seed`, `max_game_secs`, `map_version`, `balance_version`, `engine_version`, `config` as the TOML text, `seats` as kind and label);
    `commands` (`tick`, `entries` from the command log);
    `event` (`tick`, `event`);
    `snapshot` (the Task 8 snapshot, every 10 ticks, `tick` 0 included);
    and a final `end` (`outcome`) or `aborted` (`reason`, `tick`).
  - `@dataclass class VerifyReport`: `ok: bool`, `ticks: int`, `snapshots_checked: int`, `mismatches: list[str]`.
  - `verify_replay(path: Path) -> VerifyReport`: a fresh `Engine` with no bot seats and the header's seed and cap, which issues every recorded command at its tick in recorded order (with its recorded `source`), checks that each command's result matches the recorded one, compares every snapshot's hash at its tick, and checks the end outcome.
    An `aborted` replay verifies up to its last snapshot.

- [ ] **Step 1: Write failing tests**

`bot_match_replay_verifies` (all bots through `run_match` with `max_game_secs = 300`), `stub_match_replay_verifies` (mixed stub and bot seats), `tampered_replay_fails` (change one recorded command's point: a mismatch is reported), `result_json_has_spec_fields`, `transcripts_have_every_call` (line count equals decisions per seat), `refuses_non_empty_out_dir`, `aborted_match_leaves_valid_files` (a stub that raises on its third call: every file parses line by line, `result.json` says `aborted`, and the replay verifies).

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Checks pass; commit recorder and verifier separately; push.**

---

### Task 15: Command line, example matches, README

**Files:**
- Create: `python/moba_env/__main__.py`, `matches/bots.toml`, `matches/stub.toml`, `matches/qwen-vs-inkling.toml`, `python/tests/test_cli.py`
- Modify: `pyproject.toml` (`[project.scripts] moba-env = "moba_env.__main__:main"`), `README.md`, `docs/milestone-2-backlog.md`

**Interfaces:**
- Produces:
  - `moba-env run CONFIG --out DIR [--no-preflight]`: runs the match with a `FileRecorder`, prints a progress line every game minute (time, kills, structures, calls made, invalid decisions so far) and a final summary table like `moba run`'s, and exits 0, or 1 on a config or preflight error with the message.
  - `moba-env verify REPLAY`: prints the report and exits 0 when `ok`, else 1.
  - `matches/bots.toml` (ten bots), `matches/stub.toml` (Blue stub seats that push their lanes, Red bots), and `matches/qwen-vs-inkling.toml` (a template with both teams as `llm`, placeholder base URLs, model ids, and key variables, with comments on what to fill in).

- [ ] **Step 1: Write failing tests**

`cli_runs_bots_and_verifies` (subprocess: `run matches/bots.toml` with `max_game_secs` overridden to 300 through a copied config, then `verify`, both exit 0), `cli_config_error_exits_1`.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.**
- [ ] **Step 4: End to end by hand: run `matches/bots.toml` and `matches/stub.toml` to completion, verify both replays, and read `result.json`, a transcript, and the printed tables; fix anything that reads wrong.**
- [ ] **Step 5: README: milestone 2 is done; Python setup (`uv sync`), a `MobaEnv` example, a Rust API example (`GameConfig`, `Game::new`, `observe`, `issue_observed`, `tick`, from the backlog's "Documentation" bullet), running a match, the config reference, the outputs, verifying a replay, and the validation still to run (spec 10).**
  Move the documentation bullet in the backlog file.
- [ ] **Step 6: Checks pass; commit the CLI, the examples, and the README separately; push.**

---

### Task 16: First real match

This task needs a model endpoint and key from the user; the controller asks for them when it gets here.

**Files:**
- Create: `matches/first-match.toml`, `docs/first-match.md`

- [ ] **Step 1: With the user's endpoints, write `matches/first-match.toml` (Qwen as Blue and Inkling as Red, or the pair the user names).**
- [ ] **Step 2: Smoke run with `max_game_secs = 240`; read every seat's transcript for parse failures, rejects, and prompt misunderstandings; fix what the scaffold causes (with a test for each fix) without tuning it toward either model.**
- [ ] **Step 3: The full match; verify its replay.**
- [ ] **Step 4: `docs/first-match.md`: the setup, the result, the per-seat table, invalid decision rates, tokens, cost, wall-clock time, and notable decisions and chat lines quoted from the transcripts; commit the config, the summary, and the result (the run directory stays out of git unless the user wants it in).**
- [ ] **Step 5: Push; report to the user, including what spec section 10's remaining checks (stronger beats weaker across side swaps, the chat ablation) need: a series runner, which is milestone 3.**
