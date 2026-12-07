# Milestone 2 backlog

Everything milestone 1 deferred, so it outlives the milestone's working notes.
It comes from the final review's ledger triage (its DEFER rows, and the deferred parts of MUST-FIX rows), the minors the final fix wave left open, and the review's recommendations 4 and 5.
Numbers in brackets are lines of the milestone 1 progress ledger.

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

## Closed in milestone 2

- `AttackUnit` ending its order one tick early for a target that left sight in its death tick [197]: the vision phase notes the units each team saw go (`Game::seen_going`), and only those end the order at once.
  Any other target ends it after a full second out of sight.
- `{ .. }` patterns in the observation-id mapping [197]: every field is bound by name, so a new one fails to compile until it is mapped or listed.
- `TeamIds::view` silently mapping a never-seen id [197]: debug builds panic on it.
- The fog-equality test comparing one instant [197]: it compares Blue's observations every game second for 100 s.
- A straight-line chase idling under the repath throttle after losing line of sight [82]: a chase with no planned path to follow plans one at once.
- `first_blocked`'s float edge and the bounds check duplicated in `path.rs` [47]: the walk always reaches the end cell and reports `t` at most 1.0, and A* uses `cell_open_signed`.
  Before, a segment whose crossing into a wall end cell rounded just past `t = 1` read as clear.
- `clamp_length` overflowing beyond about 1.8e19 [120]: a vector too long to square is divided by its largest component first, so the result stays finite up to `f32::MAX`.
- Kill credit falling back to `sources.first()` for non-champion kills [108]: with no champion among the lethal hits, the other sources still on the map compete through `ties::pick`.
- Recall's `draw_thresholds` running on issue, and `call_at` outliving its objective [210]: a bot draws its thresholds when a recall completes, and the jungler drops a call whose objective died.
- Bots' `can_come` counting allies healing in the fountain, recalling, or running home [214]: an ally counts when it stands at the pit, or has the join HP and could walk there in a straight line at its champion's base move speed before the call lapses.
- The controller's Retreat picking a tower that may lie ahead [184]: it heads for the nearest standing allied tower closer to the fountain than the champion, and for the fountain when there is none.
- Camp buffs and the Titan blessing staying on a dead champion [147]: the death phase drops them.
- `landmark("mid lane")` returning `None` [197]: it resolves to "map center" through `map::LANDMARK_ALIASES`.
- `state_hash` leaving out most simulation state (review recommendation 4) [74, 102, 108, 121, 148]: it feeds every field the simulation carries across ticks, each struct unpacked by name so a new field fails to compile until it is hashed, and its doc comment names what it leaves out (the map, the balance beyond its version, and the sighting index).
- Item slots colliding in the hash [157]: a slot's id and stack count are hashed as separate words.
- No known-answer vectors for SplitMix64, FNV-1a, and the observed-id permutation (review recommendation 4) [36]: tests pin values computed in Python, and each seed domain is pinned at its call site.
- No golden full-match state hash (review recommendation 4): `GOLDEN_SEED1_HASH` in `tests/full_game.rs` pins the final hash of the default seed 1 bot match, and the CI release step checks it on Linux.
- Every purpose keyed on `config.seed` (review recommendation 5) [210]: each draws from its own key, `rng::derive_seed(seed, domain)`, the first 8 bytes of SHA-256 over a domain string and the seed, which cannot be inverted back to the seed.
- Whether game seeds are secret (review recommendation 5): seeds are public once a match is over, since replays publish them, and no observation shows them.
- Same-site ties on one tick drawing alike [203]: `ties::pick` salts its hash with the observable key of the unit the tie is broken for.
- The `ties.rs` doc claiming that units with equal observable keys are indistinguishable [203]: it now says they are ordered alike, though an observer may still tell them apart.
- `controller.rs` repeating blocks and due a `controller/farm.rs` split [184]: `Farm` and `Push` live in `controller/farm.rs`, and `stop_and_hold`, `target_or_nearest`, and `is_visible_enemy_minion` replace the repeated blocks.
- `abilities.rs` due a `summoners.rs` split, with test helpers duplicated [134]: summoner spells live in `abilities/summoners.rs`, and the tests take `learn_all`, `issue_cast`, and `reach_level` from `testkit`.
- `bots/mod.rs` due a split, and `jungler::call` shadowing a name [210, 245]: leveling and shopping live in `bots/shop.rs`, the match driver and `BotSeats` in `bots/driver.rs`, and the tests in `bots/tests.rs`; `jungler::call` is now `call_objective`.
- `Effect::HealOneOf` panicking on an empty candidate list [134]: an empty list heals no one, which a test checks.
- The unused `MonsterKind::ALL` and the undocumented reset in `testkit::spawn_monster` [147]: the constant is gone, and the helper's doc says when the monster AI resets the monster and how to keep damage on it.
- Duel assembly duplicated in `tests/full_game.rs` and the CLI's `stats.rs` [245]: `metrics::run_duel` plays one duel, and `metrics::duels` assembles every champion's level 6 duel for both.
- Measurements mapping to `TARGETS` by bare index [221]: each row carries a `Metric` key that `measurements` matches on, and a test pins one row per metric in row order.
- The render title duplicating `clock()` [221]: it calls `clock()`.
- The camp-seen-empty rule duplicated in a test helper [197]: `ClearCamp` and the helper share `sees_camp_spots`.

## Kept, with reason

- `nearest_walkable` breaks its last distance tie by `ix + iy` (`map/grid.rs:237`), which favours Blue's side for a wall point exactly on the x+y=12000 mirror line [244].
  It stays as it is: no caller on the standard map reaches it, since every anti-diagonal landmark and both pits are walkable.
  Give it a team-aware final key if a caller ever can.
- Target choices break exact ties by what the choosing team sees (`ties::side_key`), but two units alike in position, kind, and team still fall back to unit order.
  It stays: reaching it needs two such units on the exact same point.
- There is no global path budget for many minions chasing at once [108].
  It stays: the engine is inside its 2-second target, and a budget shared by both teams' minions would make one side's paths wait on the other's by unit order.
- The Titan call level of 11 puts the first attempt near 25:00 [214].
  It stays: it is a tunable, and it changes only if pacing needs it.
