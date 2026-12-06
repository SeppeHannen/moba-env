# Milestone 2 backlog

Everything milestone 1 deferred, so it outlives the milestone's working notes.
It comes from the final review's ledger triage (its DEFER rows, and the deferred parts of MUST-FIX rows), the minors the final fix wave left open, and the review's recommendations 4 and 5.
Numbers in brackets are lines of the milestone 1 progress ledger.

## Determinism, hashing, and replay

- Widen `state_hash` to all simulation state before recording and replay verification (review recommendation 4).
  Today it leaves out projectiles, zones, dashes, pending casts and hits, attack state, status contents, ability ranks and cooldowns, jungle timers and Ember stacks, monster leash state, minion waypoint and aggro state, team state, the outcome, and tower ramp and respawn timers [74, 102, 108, 121, 148].
- When widening it, hash an item's id and stack count separately, since `(index + 1) * 16 + count` collides once a stack can reach 16 [157].
- Add known-answer vectors for SplitMix64, FNV-1a, and the observed-id permutation, so a change to any of them fails a test instead of silently changing observed ids, ties, and hashes (review recommendation 4) [36].
- Pin one golden full-match state hash in CI on Linux (review recommendation 4).

## Seeds and randomness

- Derive a separate seed for each purpose (observed ids, ties, each bot) from the game seed with domain separation, instead of keying all of them on `config.seed` (review recommendation 5) [210].
  SplitMix64 is a bijection, so a key derived by SplitMix64 alone can be inverted back to the seed; use a one-way derivation.
- Decide whether game seeds are secret before publishing recordings, since a known seed reveals observed-id permutations and tie outcomes (review recommendation 5).
- Same-site ties on the same tick are perfectly correlated; add the context unit's observable key to the hash salt in `ties::pick` [203].
- The `ties.rs` doc overclaims that units with equal observable keys are indistinguishable to an observer; reword it [203].

## Fairness and fog

- `nearest_walkable` breaks its last distance tie by `ix + iy` (`map/grid.rs:232`), which favours Blue's side for a wall point exactly on the x+y=12000 mirror line [244].
  No caller on the standard map reaches it (every anti-diagonal landmark and both pits are walkable), so it is deferred with that ruling; give it a team-aware final key if a caller ever can.
- Target choices now break exact ties by what the choosing team sees (`ties::side_key`), but two units alike in position, kind, and team still fall back to unit order; reaching that needs two such units on the exact same point.
- `AttackUnit` ends its order one tick early when the target was visible at the start of its death tick but left sight during it; it leaks nothing new [197].
- The observation-id mapping matches `UnitId` with `{ .. }` patterns, so a new field would compile unmapped; bind fields explicitly [197].
- `TeamIds::view` silently maps a never-seen id to `permute(u32::MAX)`; add a `debug_assert` [197].
- The fog-equality test compares one instant; compare every second [197].

## Rules and engine hardening

- A straight-line chase leaves `path_goal` unset, so after losing line of sight the chaser can idle up to 9 ticks under the repath throttle [82].
- `first_blocked` has a float edge where `t` can exceed 1.0, and `path.rs` duplicates the bounds check in `grid.rs` (`cell_open_signed`) [47].
- `clamp_length` overflows for coordinates beyond about 1.8e19, so huge points collapse to the caster's position [120].
- Kill credit falls back to `sources.first()` for non-champion kills (`economy.rs:244`) [108].
- There is no global path budget for many minions chasing at once [108].
- Recall's `draw_thresholds` run when Recall is issued rather than when it completes, and a bot's `call_at` survives the objective's death [210].
- Bots' `can_come` counts allies healing in the fountain, recalling, or running home, so a doomed gather can hold for up to 45 s, and the Titan call level of 11 puts the first attempt near 25:00 [214].
- The controller's Retreat picks the nearest tower in a straight line, which may lie ahead of the champion [184].
- Camp buffs and the Titan blessing stay in a dead champion's statuses until it respawns; only its own `SelfView` shows them, so nothing leaks [147].
- `landmark("mid lane")` returns `None` while "top lane" and "bot lane" resolve [197].

## Code structure

- `controller.rs` repeats blocks (stop, cancel, and Hold three times; current target else nearest three times; the visible enemy minion test twice) and is due a `controller/farm.rs` split [184].
- `abilities.rs` is due a `summoners.rs` split, and its tests duplicate helpers (`learn_all`, `cast_as`, and others) [134].
- `bots/mod.rs` is due a split of its shop and level logic, its driver, and its test module, and `jungler::call` shadows a name [210, 245].
- `Effect::HealOneOf` would panic on an empty candidate list, which nothing builds today (`abilities.rs:300`) [134].
- `MonsterKind::ALL` is an unused public constant, and `testkit::spawn_monster` runs monster AI, an undocumented reset trap [147].
- Duel assembly is duplicated in `tests/full_game.rs` and the CLI's `stats.rs`; move it to `metrics` [245].
- Measurements map to `TARGETS` by bare index, so a swap would go unnoticed [221].
- The render title duplicates `clock()` [221].
- The camp-seen-empty rule is duplicated in a test helper [197].

## Tests to add

- `Seat` and `Team` index round-trips, and `clamp_length` with degenerate segments [37].
- Pathing from inside a wall and from or to points off the map, `nearest_walkable` against brute force, and Flash with `from == to` [45].
- Pit opening counts, walkable camp monster spots, and outer, inner, and base tower order by distance from base [60].
- `StructureDestroyed` emission, killer `None` for non-champion kills, multiple and partial shields, and untracked ally damage [75].
- Economy edges: an assister outside the experience radius, the late-game respawn multiplier, multi-level carry-over, and passive gold while dead [88].
- Persistent item mods surviving respawn, and same-tick hits on units already at 0 HP consuming shields or on-hit effects [95].
- Minion two- and three-shot kills, barracks respawn re-protection, and adjacent towers falling on the same tick [102].
- The straight-walk fallback when `plan_path` fails [112].
- Validation order pairs (NotLearned before OnCooldown, OnCooldown before NotEnoughMana, Dead before Disabled), and a real tower in `enemy_unit_target_checks` [120].
- Ability coverage: Hunt out of range or on a non-champion, Bulwark out of range, Smite and Heal while stunned, and Heal at the edge of its range [134].
- The jungle re-pick clause, `ObjectiveSpawned` on respawn, Ember kills beyond four still rewarding, and Fury on ranged attacks [147].
- Items: max-HP buy and sell HP direction, and level-up with items [157].
- Projectiles and dashes tracking invisible targets, skillshots and zones hitting hidden units, and ward immunity to zones, lines, minions, and towers; replace the 900.0 literal in a vision test with the Balance ward sight [169].
- Controller orders: `AttackUnit` aim and queue asserts, and fog tests beyond Hold and AttackMove [184].
- Measurement: kill time-to-kill can use a stale engagement, a side-balance sample under 40 games is not flagged, and level at 35 min falls back to the final level [221].
- `jungler_clears_first_camp_by_150s` counts any clear on that side [210].
- Minor test hygiene: `walkable_region_is_connected` truncates instead of using `cell_of`, economy tests use 500.0 starting-gold literals, and the reject-rate test counts the whole match against a plan that says 15 minutes [245].
- The reject-rate test's doc comment claims a top laner issues fewer than a hundred commands per match, but 70 to 128 were measured, and the name `bots_spend_gold_by_10min` no longer matches what the test checks [245].
- `waves_repeat_every_30s` tells a fresh wave apart with a fragile heuristic [108].

## Renderer

- Minion markers overlap tower markers and each other; the milestone 3 replay viewer should keep them apart.

## Documentation

- Add a Rust API example to the README (GameConfig, `Game::new`, `observe`, `issue_observed`, `tick`) with the milestone 2 docs [245].

## Open design questions for the user

- Scripted-bot games have about 3.2 kills each (measured on balance version 3 over seeds 1 to 120); is that enough fighting for the environment's purpose?
- The first Titan kill decides about 96% of scripted-bot games; should one objective weigh that much?
- Mender's heals (Mend 18 to 42, Sanctuary 45 to 105) are small beside Bind's 455 to 1,130 damage; does that meet spec section 6's "no role useless" and spec section 9's "support heals"?
- The median time-to-kill of champion kills was 5.6 s on held-out seeds 81 to 120 under balance version 3, under the 6 s floor; on version 4 it is 6.5 s there and 6.9 s over seeds 1 to 400, but it sits close to the floor, so should the floor or the kits move?

## Closed by the final fix wave

These deferred rows needed no further work after the final fix wave.
- Exact `f32` time-cap tiebreak [101]: the tiebreak now compares whole gold.
- Zero-speed last-hit overflow [184]: the flight arithmetic saturates.
- `observe` panic for `Seat(10)` and up [197]: documented under `# Panics`.
- `jungler_ahead_on_score_calls_titan_early` covering Blue only [244]: it covers both teams.
- No `rust-version` [38]: the workspace declares 1.88, the verified minimum.
- Line-hit ties and Arc Bolt on the caster's own point [120]: ties go through `ties::pick`, and the self-point is rejected.
- 120 s determinism test [210]: a release-only full-match determinism test runs in CI.
