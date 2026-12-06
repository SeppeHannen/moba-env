# Milestone 1: Engine and Bots Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A deterministic, headless Rust simulation of the full 5v5 game in the spec, with scripted bots for every role and a CLI, so that bot-vs-bot games run to completion.

**Architecture:** A dependency-free library crate `moba-core` holds all game rules and runs on a fixed 20 Hz tick.
Units live in one `Vec<Unit>` sorted by stable `UnitId`; every system iterates in id order so results are deterministic.
A binary crate `moba-cli` renders the map and game states to SVG, runs scripted matches, and benchmarks.

**Tech Stack:** Rust 1.94 (edition 2024), cargo workspace, `clap` (CLI only), GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-05-moba-env-design.md` (sections 5, 6 including 6.13 balance targets, 7, 9, 11, 12 milestone 1).
Read it before your task; numbers in section 6 are the starting values this plan refers to.

## Global Constraints

- Workspace members: `crates/moba-core` (lib), `crates/moba-cli` (bin `moba`). Edition 2024.
- `moba-core` has zero dependencies and no file, network, clock, or thread access.
- Floats are `f32`. Game logic uses only `+ - * /`, `sqrt`, `abs`, `min`, `max`, `floor`, `ceil`, `clamp`. No `sin`, `cos`, `atan2`, `powf`, `exp`, `ln` anywhere in `moba-core`.
- No `HashMap`/`HashSet` in `moba-core`. Use `Vec`, arrays, or `BTreeMap`.
- All systems iterate units in ascending `UnitId` order. Blue before Red only where id order already implies it.
- Time is stored in ticks (`u32`). `TICKS_PER_SEC = 20`. Convert seconds with `secs(f32) -> Tick`.
- Map is 12,000 by 12,000 units, origin bottom-left, y up. Navigation cell is 50 units (240 by 240). Red is Blue reflected: `mirror(p) = (12000 - p.y, 12000 - p.x)`.
- Ranges are edge to edge: `a` is in range of `b` when `distance(a, b) <= range + a.radius + b.radius`.
- Names exactly as in the spec: champions Gravel, Thorn, Vesper, Quill, Mender; objectives Ember, Titan; camps Haste, Fury, Bats, Golem, Boars, Lizards; structures Tower, Barracks, Core, Fountain.
- Every commit passes `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
- Commit messages: conventional prefix (`feat:`, `test:`, `fix:`, `chore:`), no co-author trailers. Push to `origin main` after each task.
- No em dash characters in code, comments, or docs.
- Nothing may panic on any `Command` input. Invalid input returns `Err(Reject)`.
- Balance rule: every tunable number (stats, growth, ability numbers, gold, experience, timers, tower, minion and monster stats, item costs and stats, sight radii, leash ranges) is a field of `Balance` in `balance.rs`, never a `const` in game logic.
  Numbers this plan gives are the `Default` values of those fields.
  Each task adds a sub-struct for its module (for example `Balance.economy: EconomyBalance`) with its values.
  Game code reads them through `game.balance()`; free functions that need them take the sub-struct as their first parameter (for example `xp_to_next(&EconomyBalance, level)`).
  Tests take expected values from `Balance::default()` unless the plan pins a number.
  `Balance.version: u32` starts at 1 and is bumped whenever a default changes.
  Fixed rules of the game (tick rate, map size, the order of towers in a lane, number of item slots) stay `const`.
- No `NaN` may enter game state. Normalizing a zero vector returns zero.

## Review Focus

1. Orders naming dead, unknown, compacted-away, neutral, or not-visible units: expect `Err(Reject::...)`, never a panic or a stuck champion. Tests: Task 4 (`attack_unknown_or_dead_target_rejected`), Task 7 (`stale_minion_id_lookup_returns_none`), Task 12 (`attack_not_visible_rejected`).
2. Points outside the map or inside walls (MoveTo, Flash, Blink, ground casts, PlaceWard): expect clamping to the nearest valid point, never a panic or an endless path. Tests: Task 2 (`nearest_walkable_clamps_into_map`), Task 8 (`ground_cast_clamped_to_range_and_map`), Task 13 (`move_to_wall_or_offmap_goes_to_nearest_walkable`).
3. Commands for dead champions: Buy, Sell, LevelUp allowed; everything else `Reject::Dead`. Test: Task 13 (`dead_champion_command_rules`).
4. Same-tick outcomes: two champions killing each other, both cores falling on one tick, minions killed by towers. Expect both deaths credited, a draw, and no last-hit gold. Tests: Task 5 (`mutual_kill_same_tick`), Task 6 (`both_cores_same_tick_is_draw`, `tower_last_hit_gives_no_gold`).
5. Zero-length geometry: target at the attacker's exact position, dash to own position, skillshot aimed at self. Expect no `NaN`, no panic. Tests: Task 1 (`normalized_zero_is_zero`), Task 4 (`attack_at_zero_distance_no_nan`), Task 9 (`dash_to_own_position_is_noop`).

## File Structure

```
Cargo.toml                         workspace
.github/workflows/ci.yml           fmt, clippy, test, release-only slow tests
crates/moba-core/src/
  lib.rs                           module list and re-exports
  types.rs                         Tick, secs, Team, Lane, Role, Seat, UnitId, Slot
  math.rs                          Vec2
  rng.rs                           Rng (SplitMix64)
  hash.rs                          StateHasher (FNV-1a 64)
  map/mod.rs                       MapData, StructureSpec, CampSpec, Landmark, mirror
  map/grid.rs                      NavGrid: walls, bushes, line of sight, raycasts
  map/path.rs                      find_path (A* + smoothing)
  map/standard.rs                  the standard map definition
  balance.rs                       Balance (every tunable number) and its sub-structs
  stats.rs                         Stats, StatMods, DamageType, mitigate, haste
  unit.rs                          Unit, UnitKind, per-kind state structs, Status
  champions/mod.rs                 ChampionKind, ChampionDef, ability dispatch
  champions/{gravel,thorn,vesper,quill,mender}.rs
  abilities.rs                     AbilityDef, Targeting, cast validation, level-up rules
  effects.rs                       dashes, line projectiles, zones, shields, heals, CC
  combat.rs                        basic attacks, homing projectiles, apply_damage
  economy.rs                       gold, experience, levels, respawn timers
  structures.rs                    towers, barracks, core, fountain
  minions.rs                       wave schedule, minion stats and AI
  jungle.rs                        camps, monsters, buffs, Ember, Titan
  items.rs                         ItemId catalog, shop rules
  vision.rs                        team visibility, bushes, wards
  orders.rs                        Command, StandingOrder, Action, Reject, issue()
  controller.rs                    per-tick execution of standing orders
  observe.rs                       SeatObservation and views
  events.rs                        Event
  game.rs                          GameConfig, Game, tick pipeline, Outcome
  bots/mod.rs, bots/*.rs           ScriptedBot per role, run_bot_match
  metrics.rs                       MatchMetrics collected from bot games
  testkit.rs                       #[cfg(test)] helpers
crates/moba-core/tests/full_game.rs
crates/moba-cli/src/{main.rs,render.rs,stats.rs,tune.rs}
```

## Tick pipeline (decided here, used by every task)

`Game::tick()` runs these phases in order, each iterating units in id order:
1. `spawn_phase`: waves, camps, objectives, barracks respawns, champion respawns, passive gold.
2. `status_phase`: expire statuses, apply burns and regeneration, recompute effective stats.
3. `ai_phase`: champions run their standing order (`controller.rs`), then minions, towers, monsters choose targets and movement.
4. `movement_phase`: dashes, then path following.
5. `combat_phase`: attack windups resolve, projectiles and zones advance and deal damage.
6. `death_phase`: mark deaths, award gold and experience, structure consequences, events, outcome check.
7. `vision_phase`: recompute `visible_to` for every unit.
8. `cleanup_phase`: drop dead minions, monsters, expired wards, finished projectiles and zones; `tick += 1`.

Commands issued between ticks via `Game::issue` take effect on the next `tick()`; immediate actions are validated and applied inside `issue`.

---

### Task 1: Workspace, core types, math, RNG, hashing, CI

**Files:**
- Create: `Cargo.toml`, `.gitignore`, `.github/workflows/ci.yml`
- Create: `crates/moba-core/Cargo.toml`, `crates/moba-core/src/{lib.rs,types.rs,math.rs,rng.rs,hash.rs}`
- Create: `crates/moba-cli/Cargo.toml`, `crates/moba-cli/src/main.rs`

**Interfaces:**
- Produces (`types.rs`):
  - `pub type Tick = u32; pub const TICKS_PER_SEC: u32 = 20; pub const DT: f32 = 0.05; pub fn secs(s: f32) -> Tick` (rounds to nearest tick)
  - `pub enum Team { Blue, Red }` with `other()`, `index() -> usize`, `ALL`
  - `pub enum Lane { Top, Mid, Bot }` with `ALL`, `index()`
  - `pub enum Role { Top, Jungle, Mid, Bot, Support }` with `ALL`, `index()`
  - `pub struct Seat(pub u8)` with `team()`, `role()`, `ALL: [Seat; 10]`, `of(team, role)`; seats 0-4 Blue, 5-9 Red, role order as `Role::ALL`
  - `pub struct UnitId(pub u32)`
  - `pub enum Slot { Q, W, E, R }` with `index()`
  - All derive `Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash`.
- Produces (`math.rs`): `pub struct Vec2 { pub x: f32, pub y: f32 }` (Copy, PartialEq, Debug, Default) with `new`, `ZERO`, `Add/Sub/Neg/Mul<f32>/Div<f32>`, `dot`, `length`, `length_sq`, `distance`, `distance_sq`, `normalized` (zero in, zero out), `clamp_length(max)`, `move_towards(target, max_step) -> Vec2`, `distance_to_segment(a, b) -> f32`.
- Produces (`rng.rs`): `pub struct Rng` with `new(seed: u64)`, `next_u64`, `next_f32` (in `[0, 1)`), `range_u32(lo, hi_exclusive)`.
- Produces (`hash.rs`): `pub struct StateHasher` with `new()`, `u32`, `u64`, `f32` (hashes `to_bits`), `bool`, `finish() -> u64`.

- [ ] **Step 1: Scaffold the workspace**

`Cargo.toml` workspace with `resolver = "3"`, both members, `[workspace.package] edition = "2024"`, `[profile.release] debug = 1`.
`moba-cli` depends on `moba-core` (path) and `clap` with the `derive` feature; `main.rs` has a clap `Cli` with no subcommands yet besides `version`.
CI workflow on push and pull request: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and `cargo test --release -- --ignored --skip bench_`.

- [ ] **Step 2: Write failing tests**

```rust
// types.rs
#[test] fn secs_rounds_to_ticks() { assert_eq!(secs(1.0), 20); assert_eq!(secs(0.75), 15); assert_eq!(secs(0.0), 0); }
#[test] fn seat_team_and_role() {
    assert_eq!(Seat(0).team(), Team::Blue); assert_eq!(Seat(4).role(), Role::Support);
    assert_eq!(Seat(7).team(), Team::Red); assert_eq!(Seat(7).role(), Role::Mid);
    assert_eq!(Seat::of(Team::Red, Role::Jungle), Seat(6));
}
// math.rs
#[test] fn normalized_zero_is_zero() { assert_eq!(Vec2::ZERO.normalized(), Vec2::ZERO); }
#[test] fn distance_345() { assert_eq!(Vec2::new(0.0, 0.0).distance(Vec2::new(3.0, 4.0)), 5.0); }
#[test] fn move_towards_does_not_overshoot() {
    let p = Vec2::new(0.0, 0.0).move_towards(Vec2::new(10.0, 0.0), 25.0); assert_eq!(p, Vec2::new(10.0, 0.0));
}
#[test] fn distance_to_segment_perpendicular() {
    assert_eq!(Vec2::new(5.0, 3.0).distance_to_segment(Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0)), 3.0);
}
// rng.rs
#[test] fn rng_is_deterministic() { let (mut a, mut b) = (Rng::new(42), Rng::new(42)); for _ in 0..1000 { assert_eq!(a.next_u64(), b.next_u64()); } }
#[test] fn rng_f32_in_unit_interval() { let mut r = Rng::new(7); for _ in 0..10_000 { let x = r.next_f32(); assert!((0.0..1.0).contains(&x)); } }
// hash.rs
#[test] fn hasher_sensitive_to_order_and_value() {
    let h = |v: &[u32]| { let mut s = StateHasher::new(); for x in v { s.u32(*x); } s.finish() };
    assert_ne!(h(&[1, 2]), h(&[2, 1])); assert_eq!(h(&[1, 2]), h(&[1, 2]));
}
```

- [ ] **Step 3: Run `cargo test -p moba-core`; expect compile failures for the missing items.**

- [ ] **Step 4: Implement the items in the Interfaces block.**

`Rng` is SplitMix64; `next_f32` uses the top 24 bits divided by `2^24`.

- [ ] **Step 5: Run `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`; expect all pass.**

- [ ] **Step 6: Commit `chore: workspace scaffold, core types, math, rng, hashing, CI` and push.**

---

### Task 2: Navigation grid and pathfinding

**Files:**
- Create: `crates/moba-core/src/map/mod.rs` (module declarations, `MAP_SIZE`, `CELL`, `GRID_W`, `mirror`), `map/grid.rs`, `map/path.rs`

**Interfaces:**
- Consumes: `Vec2` (Task 1).
- Produces:
  - `pub const MAP_SIZE: f32 = 12000.0; pub const CELL: f32 = 50.0; pub const GRID_W: usize = 240;`
  - `pub fn mirror(p: Vec2) -> Vec2` (`(MAP_SIZE - p.y, MAP_SIZE - p.x)`)
  - `pub type BushId = u16;`
  - `pub struct NavGrid` with:
    - `new_open() -> NavGrid`
    - `add_wall_polygon(&mut self, poly: &[Vec2])`; `add_bush_polygon(&mut self, id: BushId, poly: &[Vec2])` (rasterize by cell centre inside polygon, even-odd rule)
    - `is_walkable(&self, p: Vec2) -> bool` (outside the map is not walkable)
    - `bush_at(&self, p: Vec2) -> Option<BushId>`
    - `line_of_sight(&self, a: Vec2, b: Vec2) -> bool` (no wall cell on the segment; walk cells with a DDA)
    - `advance_until_wall(&self, from: Vec2, to: Vec2) -> Vec2` (farthest walkable point on the segment before the first wall cell)
    - `nearest_walkable(&self, p: Vec2) -> Vec2` (clamp into the map, then the closest walkable cell centre by ring search; returns `p` if already walkable)
    - `flash_destination(&self, from: Vec2, to: Vec2) -> Vec2` (`to` if walkable, else step back toward `from` in 25-unit steps until walkable)
  - `pub fn find_path(grid: &NavGrid, from: Vec2, to: Vec2) -> Option<Vec<Vec2>>`: waypoints after `from`, last waypoint is `to` (or `nearest_walkable(to)`); `None` only when no walkable route exists. A* with 8-neighbour moves and octile heuristic, no corner cutting through walls, then string-pulling smoothing with `line_of_sight`.

- [ ] **Step 1: Write failing tests in `map/grid.rs` and `map/path.rs`**

```rust
fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec2> { vec![Vec2::new(x0,y0), Vec2::new(x1,y0), Vec2::new(x1,y1), Vec2::new(x0,y1)] }
fn walled() -> NavGrid { let mut g = NavGrid::new_open(); g.add_wall_polygon(&rect(5000.0, 0.0, 5100.0, 11000.0)); g }

#[test] fn mirror_is_involution() { let p = Vec2::new(1234.0, 567.0); assert_eq!(mirror(mirror(p)), p); }
#[test] fn outside_map_not_walkable() { let g = NavGrid::new_open(); assert!(!g.is_walkable(Vec2::new(-1.0, 10.0))); assert!(!g.is_walkable(Vec2::new(12000.0, 10.0))); }
#[test] fn wall_blocks_walk_and_sight() {
    let g = walled(); assert!(!g.is_walkable(Vec2::new(5050.0, 500.0)));
    assert!(!g.line_of_sight(Vec2::new(4000.0, 500.0), Vec2::new(6000.0, 500.0)));
    assert!(g.line_of_sight(Vec2::new(4000.0, 11500.0), Vec2::new(6000.0, 11500.0)));
}
#[test] fn bush_lookup() { let mut g = NavGrid::new_open(); g.add_bush_polygon(3, &rect(100.0,100.0,400.0,400.0));
    assert_eq!(g.bush_at(Vec2::new(250.0, 250.0)), Some(3)); assert_eq!(g.bush_at(Vec2::new(600.0, 250.0)), None); }
#[test] fn advance_until_wall_stops_short() { let p = walled().advance_until_wall(Vec2::new(4500.0, 500.0), Vec2::new(5500.0, 500.0)); assert!(p.x < 5000.0 && p.x > 4900.0); }
#[test] fn flash_destination_backs_out_of_wall() { let g = walled(); let p = g.flash_destination(Vec2::new(4700.0, 500.0), Vec2::new(5060.0, 500.0)); assert!(g.is_walkable(p) && p.x < 5000.0); }
#[test] fn nearest_walkable_clamps_into_map() { let g = walled();
    assert!(g.is_walkable(g.nearest_walkable(Vec2::new(-500.0, 20000.0))));
    assert!(g.is_walkable(g.nearest_walkable(Vec2::new(5050.0, 500.0)))); }
#[test] fn straight_path_when_open() { let g = NavGrid::new_open(); let to = Vec2::new(3000.0, 3000.0);
    assert_eq!(find_path(&g, Vec2::new(500.0, 500.0), to), Some(vec![to])); }
#[test] fn path_goes_around_wall() { let g = walled(); let (a, b) = (Vec2::new(4000.0, 500.0), Vec2::new(6000.0, 500.0));
    let p = find_path(&g, a, b).unwrap(); assert_eq!(*p.last().unwrap(), b);
    let mut prev = a; let mut len = 0.0; for w in &p { assert!(g.line_of_sight(prev, *w)); len += prev.distance(*w); prev = *w; }
    assert!(len > 20000.0); }
#[test] fn path_none_when_target_enclosed() { let mut g = NavGrid::new_open();
    for r in [rect(2000.0,2000.0,3000.0,2100.0), rect(2000.0,2900.0,3000.0,3000.0), rect(2000.0,2000.0,2100.0,3000.0), rect(2900.0,2000.0,3000.0,3000.0)] { g.add_wall_polygon(&r); }
    assert_eq!(find_path(&g, Vec2::new(500.0, 500.0), Vec2::new(2500.0, 2500.0)), None); }
```

- [ ] **Step 2: Run `cargo test -p moba-core map::`; expect failures.**
- [ ] **Step 3: Implement the Interfaces block.**
- [ ] **Step 4: Run the full check command from Task 1 Step 5; expect pass.**
- [ ] **Step 5: Commit `feat: navigation grid, line of sight, A* pathfinding` and push.**

---

### Task 3: The standard map and `moba render-map`

**Files:**
- Modify: `crates/moba-core/src/map/mod.rs` (add `MapData` and spec types)
- Create: `crates/moba-core/src/map/standard.rs`
- Create: `crates/moba-cli/src/render.rs`; Modify: `crates/moba-cli/src/main.rs`

**Interfaces:**
- Consumes: Task 2.
- Produces (`map/mod.rs`):
  - `pub enum TowerTier { Outer, Inner, Base }`
  - `pub enum StructureKind { Tower { lane: Lane, tier: TowerTier }, CoreTower { index: u8 }, Barracks { lane: Lane }, Core }`
  - `pub struct StructureSpec { pub team: Team, pub kind: StructureKind, pub pos: Vec2 }`
  - `pub enum CampKind { Haste, Fury, Bats, Golem, Boars, Lizards }`; `pub struct CampId(pub u8)`
  - `pub struct CampSpec { pub id: CampId, pub side: Team, pub kind: CampKind, pub pos: Vec2, pub monster_offsets: Vec<Vec2> }`
  - `pub enum Objective { Ember, Titan }`
  - `pub struct Landmark { pub name: String, pub pos: Vec2 }`
  - `pub struct BushSpec { pub id: BushId, pub polygon: Vec<Vec2> }`
  - `pub struct MapData { pub grid: NavGrid, pub walls: Vec<Vec<Vec2>>, pub bushes: Vec<BushSpec>, pub lanes: [[Vec<Vec2>; 3]; 2], pub fountains: [Vec2; 2], pub fountain_radius: f32, pub structures: Vec<StructureSpec>, pub camps: Vec<CampSpec>, pub pits: [Vec2; 2], pub landmarks: Vec<Landmark> }`
    - `lanes[team][lane]` runs from that team's base to the enemy base.
    - `pits` is indexed by `Objective as usize` (Ember 0, Titan 1).
  - `impl MapData { pub fn standard() -> std::sync::Arc<MapData>` (built once via `OnceLock`)`; pub fn landmark(&self, name: &str) -> Option<&Landmark>; pub fn nearest_landmark(&self, p: Vec2) -> &Landmark; pub fn pit(&self, o: Objective) -> Vec2 }`
- Produces (`moba-cli/src/render.rs`): `pub fn render_map_svg(map: &MapData) -> String` (1 px = 10 units, y flipped so Blue is bottom-left; walls dark, bushes green, river tinted, lanes as thin lines, structures as team-coloured shapes, camps and pits marked, landmark labels small).
- CLI: `moba render-map [--out map.svg]`.

Layout rules (exact coordinates are the builder's call, within spec section 6.2):
- Define Blue-side primitives once (`x + y < 12000` half plus shared river pieces) and add `mirror` of each for Red. Shared pieces on the anti-diagonal must already be self-symmetric.
- Blue fountain near (600, 600), radius 600; Blue core near (1500, 1500).
- Pits on the anti-diagonal: Titan near (4200, 7800), Ember near (7800, 4200), each ringed by walls with 2 or 3 openings.
- Each team has 15 structures: per lane outer, inner, base tower and barracks (12), 2 core towers, 1 core.
- Camps: Blue west quadrant (between top lane and mid) has Haste, Bats, Golem; Blue south quadrant has Fury, Boars, Lizards; Red has the mirrors. Monster counts: Bats 4, Boars 3, Lizards 2, others 1.
- At least 8 bushes per side plus shared river bushes, placed as the spec requires.
- Landmark names are lowercase and unique. Required: `"blue fountain"`, `"red fountain"`, `"blue core"`, every structure as `"<team> <lane> <tier> tower"` (for example `"blue top outer tower"`), `"<team> core tower <n>"`, `"<team> <lane> barracks"`, every camp as `"<team> <kind> camp"` (for example `"red haste camp"`), `"titan pit"`, `"ember pit"`, `"blue west jungle"`, `"blue south jungle"`, `"red north jungle"`, `"red east jungle"`, `"top river"`, `"bot river"`, `"mid lane"`, `"top lane"`, `"bot lane"`, `"map center"`.

- [ ] **Step 1: Write failing tests in `map/standard.rs`**

```rust
fn m() -> std::sync::Arc<MapData> { MapData::standard() }
#[test] fn grid_is_mirror_symmetric() { let m = m();
    for i in 0..GRID_W { for j in 0..GRID_W { let p = Vec2::new((i as f32 + 0.5) * CELL, (j as f32 + 0.5) * CELL);
        assert_eq!(m.grid.is_walkable(p), m.grid.is_walkable(mirror(p)), "{p:?}");
        assert_eq!(m.grid.bush_at(p).is_some(), m.grid.bush_at(mirror(p)).is_some(), "{p:?}"); } } }
#[test] fn structures_are_mirrored() { let m = m(); assert_eq!(m.structures.len(), 30);
    for s in m.structures.iter().filter(|s| s.team == Team::Blue) {
        assert!(m.structures.iter().any(|r| r.team == Team::Red && r.kind == s.kind && r.pos.distance(mirror(s.pos)) < 1.0)); } }
#[test] fn pits_on_anti_diagonal() { let m = m(); for p in m.pits { assert!((p.x + p.y - 12000.0).abs() < 1.0); } }
#[test] fn twelve_camps_with_monster_counts() { let m = m(); assert_eq!(m.camps.len(), 12);
    let count = |k| m.camps.iter().find(|c| c.kind == k).unwrap().monster_offsets.len();
    assert_eq!((count(CampKind::Bats), count(CampKind::Boars), count(CampKind::Lizards), count(CampKind::Golem)), (4, 3, 2, 1)); }
#[test] fn everything_reachable_from_blue_fountain() { let m = m(); let from = m.fountains[0];
    let mut targets: Vec<Vec2> = m.structures.iter().map(|s| s.pos).collect();
    targets.extend(m.camps.iter().map(|c| c.pos)); targets.extend(m.pits); targets.push(m.fountains[1]);
    for t in targets { assert!(find_path(&m.grid, from, t).is_some(), "{t:?}"); } }
#[test] fn lane_waypoints_walkable_and_connected() { let m = m();
    for team in 0..2 { for lane in 0..3 { let w = &m.lanes[team][lane];
        for p in w { assert!(m.grid.is_walkable(*p)); }
        for pair in w.windows(2) { assert!(m.grid.line_of_sight(pair[0], pair[1])); } } } }
#[test] fn lane_towers_sit_on_their_lane() { let m = m();
    for s in &m.structures { if let StructureKind::Tower { lane, .. } = s.kind {
        let w = &m.lanes[s.team.index()][lane.index()];
        let d = w.windows(2).map(|p| s.pos.distance_to_segment(p[0], p[1])).fold(f32::MAX, f32::min);
        assert!(d < 400.0, "{s:?}"); } } }
#[test] fn bushes_per_side() { let m = m(); let blue = m.bushes.iter().filter(|b| b.polygon[0].x + b.polygon[0].y < 12000.0).count(); assert!(blue >= 8); }
#[test] fn fountain_to_fountain_mid_length() { let m = m(); let p = find_path(&m.grid, m.fountains[0], m.fountains[1]).unwrap();
    let mut prev = m.fountains[0]; let len: f32 = p.iter().map(|w| { let d = prev.distance(*w); prev = *w; d }).sum();
    assert!((15000.0..19000.0).contains(&len), "{len}"); }
#[test] fn required_landmarks_exist() { let m = m();
    for n in ["blue fountain", "red fountain", "blue top outer tower", "red bot base tower", "blue core tower 1", "red mid barracks",
              "blue haste camp", "red fury camp", "titan pit", "ember pit", "blue west jungle", "red east jungle", "top river", "map center"] {
        assert!(m.landmark(n).is_some(), "{n}"); }
    assert_eq!(m.nearest_landmark(m.fountains[0]).name, "blue fountain"); }
```
Plus in `moba-cli/src/render.rs`: `#[test] fn svg_has_all_structures()` asserting the output starts with `<svg` and contains 30 elements with `class="structure"`.

- [ ] **Step 2: Run the tests; expect failures.**
- [ ] **Step 3: Implement `MapData`, the standard layout, and `render_map_svg`.**
- [ ] **Step 4: Run tests; expect pass.**
- [ ] **Step 5: Visual check.** Run `mkdir -p target/render && cargo run -p moba-cli -- render-map --out target/render/map.svg && rsvg-convert -w 1200 target/render/map.svg -o target/render/map.png`, open the PNG, and check: three clear lanes, a river on the anti-diagonal, walled pits with openings, jungle corridors with chokepoints, bushes in the required places, structures in lane order, no wall overlapping a lane or camp. Fix and repeat until it reads as a real MOBA map. Save the final render as `docs/map.png`.
- [ ] **Step 6: Run the full check command; commit `feat: standard map and render-map` and push.**

---

### Task 4: Units, stats, combat core, game loop

**Files:**
- Create: `balance.rs`, `stats.rs`, `unit.rs`, `combat.rs`, `events.rs`, `game.rs`, `orders.rs` (types plus `issue` for the three orders below), `controller.rs` (Hold, MoveTo, AttackUnit only), `champions/mod.rs` (roster and base stats only), `testkit.rs`

**Interfaces:**
- Consumes: Tasks 1-3.
- Produces (`stats.rs`):
  - `pub struct Stats { pub max_hp, pub hp_regen, pub max_mana, pub mana_regen, pub ad, pub ap, pub armor, pub mr, pub attack_speed, pub attack_range, pub move_speed, pub ability_haste: f32 }` (Default zero, `Add`)
  - `pub struct StatMods { pub flat: Stats, pub attack_speed_pct: f32, pub move_speed_pct: f32, pub damage_dealt_pct: f32, pub damage_taken_pct: f32 }`
  - `pub enum DamageType { Physical, Magic, True }`
  - `pub fn mitigate(amount: f32, kind: DamageType, armor: f32, mr: f32) -> f32` (`amount * 100 / (100 + max(resist, 0))`; true unchanged)
  - `pub fn hasted_cooldown(base_secs: f32, haste: f32) -> f32` (`base * 100 / (100 + haste)`)
  - Effective move speed: `(base + flat) * (1 + move_speed_pct) * (1 - strongest_slow)`, minimum 110. Effective attack speed: `base * (1 + attack_speed_pct)`, capped at 2.5.
- Produces (`unit.rs`):
  - `pub struct Unit { pub id: UnitId, pub team: Option<Team>, pub kind: UnitKind, pub pos: Vec2, pub radius: f32, pub hp: f32, pub mana: f32, pub base: Stats, pub stats: Stats, pub statuses: Vec<Status>, pub attack: AttackState, pub path: Vec<Vec2>, pub alive: bool, pub visible_to: [bool; 2] }`
  - `pub enum UnitKind { Champion(Box<ChampionState>), Minion(MinionState), Structure(StructureState), Monster(MonsterState), Ward(WardState) }`
  - `pub struct ChampionState { pub seat: Seat, pub champ: ChampionKind, pub level: u8, pub xp: f32, pub gold: f32, pub skill_points: u8, pub ranks: [u8; 4], pub ready_at: [Tick; 4], pub flash_ready_at: Tick, pub spell_ready_at: Tick, pub items: [Option<ItemSlot>; 6], pub ward_charges: u8, pub ward_recharge_at: Tick, pub order: StandingOrder, pub respawn_at: Option<Tick>, pub recall_done_at: Option<Tick>, pub last_damaged_by: [Option<Tick>; 10], pub last_champion_damage: Option<(Tick, UnitId)>, pub log: ChampionLog }`. Fields owned by later tasks (`items`, wards, recall) are added now with defaults so the struct is stable.
    - `last_damaged_by[seat]`: last tick an enemy champion in that seat damaged this champion (assists, kill credit).
    - `last_champion_damage`: last tick and victim when this champion damaged an enemy champion (tower and minion aggro rules).
  - `pub struct ChampionLog { pub kills: u16, pub deaths: u16, pub assists: u16, pub minion_kills: u16, pub monster_kills: u16, pub damage_to_champions: f32, pub gold_earned: f32 }` (Task 4 fills damage; Task 5 the rest)
  - `StructureState { kind: StructureKind, respawn_at: Option<Tick>, ramp: u8, last_target: Option<UnitId> }`; `MinionState`, `MonsterState`, `WardState`: placeholder structs now; Tasks 7, 10, 12 fill them.
  - `pub struct Status { pub kind: StatusKind, pub expires_at: Tick, pub source: Option<UnitId> }`; `pub enum StatusKind { Slow(f32), Root, Stun, Shield(f32), Mods(StatMods), Burn { dps: f32 }, Revealed }`. Later tasks add variants.
  - `pub struct AttackState { pub target: Option<UnitId>, pub windup_done_at: Option<Tick>, pub next_attack_at: Tick }`
  - Radii: champion 35, melee/caster minion 25, siege and super minion 35, tower 90, barracks 120, core 150, small monster 30, buff monster 60, epic 120, ward 10.
- Produces (`champions/mod.rs`): `pub enum ChampionKind { Gravel, Thorn, Vesper, Quill, Mender }` with `for_role(Role)` and `index()`; `pub struct ChampionDef { pub base: Stats, pub growth: Stats, pub ranged: bool, pub projectile_speed: f32, pub windup_frac: f32 }`. Base numbers from spec section 6.7; mana for all but Vesper is the builder's call; growth values are the builder's call.
- Produces (`balance.rs`): `pub struct Balance { pub version: u32, pub champions: [ChampionDef; 5], pub combat: CombatBalance }` with `Default`, `pub fn champion(&self, kind: ChampionKind) -> &ChampionDef`; `CombatBalance` holds unit radii and the ranged-attack projectile speed for minions. Later tasks add `economy`, `structures`, `minions`, `jungle`, `items`, `vision` sub-structs. `Game::balance(&self) -> &Balance`.
- Produces (`events.rs`): `pub enum Event { ChampionKilled { victim: Seat, killer: Option<Seat>, assists: Vec<Seat> }, StructureDestroyed { team: Team, kind: StructureKind, by: Option<Seat> }, ObjectiveSpawned(Objective), ObjectiveKilled { objective: Objective, team: Team, by: Option<Seat> }, BarracksRespawned { team: Team, lane: Lane }, GameOver(Outcome) }` with `is_announcement(&self) -> bool` (true for all variants listed here; later tasks may add private ones).
- Produces (`orders.rs`, types complete now, behaviour completed in Task 13):
  - `pub enum Command { Order(StandingOrder), Act(Action) }`
  - `pub enum StandingOrder { Hold, MoveTo(Vec2), AttackUnit { target: UnitId, cast: Vec<Slot> }, AttackMove(Vec2), Farm(Lane), Push(Lane), ClearCamp(CampId), TakeObjective(Objective), Follow(Seat), Retreat }`
  - `pub enum CastTarget { None, Unit(UnitId), Point(Vec2) }`
  - `pub enum WardKind { Stealth, Sentry }`; `pub enum PingKind { Danger, OnMyWay, Assist, Objective }`
  - `pub enum Action { Cast { slot: Slot, target: CastTarget }, Flash(Vec2), Smite(UnitId), Heal, Recall, Buy(ItemId), Sell(ItemId), UsePotion, LevelUp(Slot), PlaceWard { pos: Vec2, kind: WardKind }, Ping { pos: Vec2, kind: PingKind } }`
  - `pub enum Reject { Dead, Disabled, InvalidTarget, NotVisible, OutOfRange, OnCooldown, NotEnoughMana, NotLearned, NoSkillPoint, CannotLevelYet, NotEnoughGold, NotInShop, InventoryFull, NotOwned, NoCharges, NotAvailable, InvalidPoint, NotImplemented }`
  - `items.rs` declares `pub enum ItemId` with one placeholder variant `HealthPotion` and `pub struct ItemSlot { pub id: ItemId, pub count: u8 }`; Task 11 fills the catalog.
- Produces (`game.rs`):
  - `pub struct GameConfig { pub seed: u64, pub max_game_secs: u32, pub spawn_waves: bool, pub spawn_jungle: bool, pub spawn_objectives: bool, pub balance: Arc<Balance> }` (`Clone`); `Default` = seed 0, 2400, all spawns true, `Balance::default()`; `GameConfig::sandbox(seed)` = all spawns false.
  - `pub enum EndReason { CoreDestroyed, TimeCap }`; `pub struct Outcome { pub winner: Option<Team>, pub reason: EndReason, pub tick: Tick }`
  - `pub struct Game { pub tick: Tick, pub config: GameConfig, pub map: Arc<MapData>, pub units: Vec<Unit>, pub projectiles: Vec<Projectile>, pub events: Vec<(Tick, Event)>, pub outcome: Option<Outcome>, next_id: u32, .. }` (no RNG: since Task 14 exact ties go to the stateless `ties::pick`, and `Rng` only keys observed ids and bot jitter)
  - `impl Game { pub fn new(config) -> Game; pub fn unit(&self, id) -> Option<&Unit>` (binary search)`; pub fn champion_id(&self, seat) -> UnitId; pub fn champion(&self, seat) -> &Unit; pub fn issue(&mut self, seat: Seat, cmd: Command) -> Result<(), Reject>; pub fn tick(&mut self); pub fn advance(&mut self, ticks: u32); pub fn game_secs(&self) -> f32; pub fn state_hash(&self) -> u64 }`
  - `pub(crate) fn apply_damage(&mut self, target: UnitId, amount: f32, kind: DamageType, source: Option<UnitId>) -> f32` (applies `damage_dealt_pct` of source and `damage_taken_pct` of target, mitigation, shields first; updates `last_damaged_by`, `last_champion_damage`, and `log.damage_to_champions` when a champion damages an enemy champion; returns HP lost)
  - `pub(crate) fn heal(&mut self, target: UnitId, amount: f32)`
  - `Game::new` spawns the 30 structures from the map and the 10 champions in their fountains (ids: structures first, then champions in seat order).
- Produces (`combat.rs`): `pub struct Projectile { pub owner: UnitId, pub team: Team, pub pos: Vec2, pub speed: f32, pub kind: ProjectileKind }`; `pub enum ProjectileKind { Homing { target: UnitId, damage: f32, dtype: DamageType, on_hit: OnHit } }` (Task 8 adds `Line`); `pub enum OnHit { None }` (later tasks add variants); `pub(crate) fn begin_attack(game, attacker, target) -> bool` (starts a windup if in range and ready; windup = `windup_frac / attack_speed` seconds, `next_attack_at` = start + `1 / attack_speed`).
- Produces (`testkit.rs`, `#[cfg(test)]`): `sandbox() -> Game`, `place(g: &mut Game, seat: Seat, pos: Vec2)`, `spawn_dummy(g, team: Option<Team>, pos, hp) -> UnitId` (a stationary minion-kind unit that never acts), `run_secs(g, s: f32)`.

- [ ] **Step 1: Write failing tests (in-module `#[cfg(test)]` blocks using `testkit`)**

```rust
#[test] fn new_game_spawns_champions_and_structures() { let g = Game::new(GameConfig::default());
    for s in Seat::ALL { let c = g.champion(s); assert!(c.pos.distance(g.map.fountains[s.team().index()]) < 600.0); }
    assert_eq!(g.units.iter().filter(|u| matches!(u.kind, UnitKind::Structure(_))).count(), 30); }
#[test] fn mitigation_formula() {
    assert_eq!(mitigate(100.0, DamageType::Physical, 100.0, 0.0), 50.0);
    assert_eq!(mitigate(100.0, DamageType::True, 300.0, 300.0), 100.0);
    assert_eq!(mitigate(100.0, DamageType::Magic, 0.0, -20.0), 100.0); }
#[test] fn shield_absorbs_before_hp() { /* dummy with Shield(50); apply 80 true damage; hp lost == 30, shield gone */ }
#[test] fn move_to_reaches_point_at_move_speed() { let mut g = sandbox(); let s = Seat(0); place(&mut g, s, Vec2::new(3000.0, 3000.0));
    g.issue(s, Command::Order(StandingOrder::MoveTo(Vec2::new(3000.0, 3345.0)))).unwrap(); run_secs(&mut g, 0.5);
    let y = g.champion(s).pos.y; assert!((y - 3172.5).abs() < 10.0, "{y}"); run_secs(&mut g, 1.0);
    assert!(g.champion(s).pos.distance(Vec2::new(3000.0, 3345.0)) < 1.0);
    assert_eq!(g.champion_state(s).order, StandingOrder::Hold); }
#[test] fn melee_attack_lands_after_windup_only() { /* Gravel adjacent to a 1000-hp neutral dummy (armor 0); AttackUnit;
    after windup-1 ticks hp == 1000; after windup ticks hp == 1000 - 64 */ }
#[test] fn ranged_attack_uses_projectile() { /* Quill 500 units from dummy: after windup a projectile exists, hp unchanged; later hp drops by 60 */ }
#[test] fn new_order_during_windup_cancels_attack() { /* issue MoveTo mid-windup; hp unchanged after windup time */ }
#[test] fn attack_rate_matches_attack_speed() { /* Gravel vs 100000-hp dummy for 10 s: hits == 6 or 7 (0.65/s) */ }
#[test] fn champion_death_emits_event_and_marks_dead() { /* apply_damage beyond hp to Seat(5) from Seat(0)'s unit;
    after tick: !alive, events contains ChampionKilled { victim: Seat(5), killer: Some(Seat(0)), .. } */ }
#[test] fn crowd_control_rules() { /* Stun: no movement, no attack start. Root: no movement, attack still starts. Slow(0.5): half distance per second */ }
#[test] fn attack_unknown_or_dead_target_rejected() { let mut g = sandbox();
    assert_eq!(g.issue(Seat(0), Command::Order(StandingOrder::AttackUnit { target: UnitId(999_999), cast: vec![] })), Err(Reject::InvalidTarget)); }
#[test] fn attack_at_zero_distance_no_nan() { /* place dummy at the champion's exact position, attack for 2 s, assert pos and hp are finite */ }
#[test] fn identical_games_hash_identically() { let (mut a, mut b) = (sandbox(), sandbox()); for g in [&mut a, &mut b] {
    g.issue(Seat(0), Command::Order(StandingOrder::MoveTo(Vec2::new(4000.0, 4000.0)))).unwrap(); g.advance(200); }
    assert_eq!(a.state_hash(), b.state_hash()); a.advance(1); assert_ne!(a.state_hash(), b.state_hash()); }
```
`Game::champion_state(seat) -> &ChampionState` is a convenience accessor added here.
Write the commented tests out fully with the stated assertions.

- [ ] **Step 2: Run the tests; expect failures.**
- [ ] **Step 3: Implement the Interfaces block and the tick pipeline (phases owned by later tasks are empty functions).**

`issue` in this task handles `Order(Hold | MoveTo | AttackUnit)`; every other command returns `Err(Reject::NotImplemented)` until its task lands.
MoveTo uses `find_path` on `nearest_walkable(point)` and re-paths only when the order changes.
AttackUnit chases (re-path when the target has moved more than 100 units since the last path) and calls `begin_attack` when in range.
`state_hash` covers tick, every unit's id, pos, hp, mana, alive, statuses count, and each champion's gold, xp, level, and order discriminant.

- [ ] **Step 4: Run the full check command; expect pass.**
- [ ] **Step 5: Commit `feat: units, combat core, and game loop` and push.**

---

### Task 5: Economy, experience, levels, respawn

**Files:**
- Create: `economy.rs`; Modify: `game.rs` (death phase, spawn phase), `champions/mod.rs` (stats by level)

**Interfaces:**
- Consumes: Task 4.
- Produces (`balance.rs`: `EconomyBalance`, default values exactly as listed; `economy.rs`: the functions):
  - `STARTING_GOLD = 500.0`, `PASSIVE_GOLD_PER_SEC = 2.0`, `PASSIVE_GOLD_START_SECS = 60.0`
  - `MINION_GOLD: melee 21, caster 14, siege 60, super 60`; `KILL_GOLD = 300.0`, `ASSIST_POOL = 150.0`, `ASSIST_WINDOW_SECS = 10.0`
  - `TOWER_GOLD_EACH = 150.0`, `BARRACKS_GOLD_EACH = 50.0`
  - `MINION_XP: melee 60, caster 30, siege 90, super 90`; `XP_SHARE_RADIUS = 1400.0`; shared XP: each of `n` champions gets `amount` if `n == 1`, else `amount * 0.65`
  - `pub fn xp_to_next(b: &EconomyBalance, level: u8) -> f32` = `xp_base + xp_step * (level - 1)` with defaults 180 and 100; max level 18 (a fixed rule)
  - `pub fn champion_kill_xp(b: &EconomyBalance, victim_level: u8) -> f32` = `140 + 30 * victim_level` by default, split equally among killer and assisters within `XP_SHARE_RADIUS`
  - `pub fn respawn_secs(b: &EconomyBalance, level: u8, game_secs: f32) -> f32` = `(4 + 2.5 * level) * (1 + 0.01 * max(0, game_minutes - 15))` by default
  - `pub(crate) fn grant_gold(game, seat, amount)`, `pub(crate) fn grant_xp(game, seat, amount)` (levels up repeatedly, +1 skill point per level, emits nothing)
- Kill credit: the killer is the source champion of the killing blow; if the killing blow came from a non-champion, credit goes to the enemy champion who most recently damaged the victim within `ASSIST_WINDOW_SECS`; if none, no kill gold.
  Assisters are other enemy champions whose `last_damaged_by` entry is within the window.
  Task 5 keeps `ChampionLog` kills, deaths, assists, minion kills, monster kills, and gold earned up to date.
- Champions spawn level 1 with 1 skill point; stats = base + growth * (level - 1); leveling keeps the HP ratio.
- Dead champions: `respawn_at` set; on respawn they appear in their fountain with full HP and mana and order `Hold`.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn starting_and_passive_gold() { let mut g = sandbox(); assert_eq!(g.champion_state(Seat(0)).gold, 500.0);
    run_secs(&mut g, 60.0); assert_eq!(g.champion_state(Seat(0)).gold, 500.0); run_secs(&mut g, 10.0); assert!((g.champion_state(Seat(0)).gold - 520.0).abs() < 0.01); }
#[test] fn xp_curve_and_cap() { let b = Balance::default(); assert_eq!(xp_to_next(&b.economy, 1), 180.0); assert_eq!(xp_to_next(&b.economy, 2), 280.0);
    let mut g = sandbox(); grant_xp(&mut g, Seat(0), 1_000_000.0); assert_eq!(g.champion_state(Seat(0)).level, 18); assert_eq!(g.champion_state(Seat(0)).skill_points, 18); }
#[test] fn level_up_raises_stats_keeps_hp_ratio() { /* damage to 50%, grant 180 xp: level 2, max_hp == base + growth, hp/max_hp == 0.5 */ }
#[test] fn last_hit_gold_to_killer_only() { /* Seat(0) and Seat(1) near an enemy melee minion; Seat(0) lands the kill: +21 gold for Seat(0), Seat(1) unchanged; both get 39 xp */ }
#[test] fn minion_killed_by_minion_gives_xp_no_gold() { /* nearby champion gets 60 xp, gold unchanged */ }
#[test] fn kill_and_assist_gold() { /* Seat(1), Seat(2) damage Seat(5); Seat(0) kills: Seat(0) +300, Seat(1) +75, Seat(2) +75 */ }
#[test] fn mutual_kill_same_tick() { /* Seat(0) and Seat(5) at 1 hp, each lands a hit on the same tick: both dead, two ChampionKilled events, both +300 */ }
#[test] fn respawn_timing() { let b = Balance::default(); assert_eq!(respawn_secs(&b.economy, 1, 300.0), 6.5); assert!((respawn_secs(&b.economy, 10, 1500.0) - 31.9).abs() < 0.01); }
#[test] fn respawn_in_fountain_full_hp() { /* kill Seat(0) at level 1, advance 6.5 s + 1 tick: alive, in fountain, hp == max_hp */ }
```

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: gold, experience, levels, respawn` and push.**

---

### Task 6: Structures, fountain, win condition

**Files:**
- Create: `structures.rs`; Modify: `unit.rs` (`StructureState`), `game.rs`

**Interfaces:**
- Consumes: Tasks 4, 5.
- Produces:
  - Tower stats: HP 3,500 (core towers 3,000), range 775, attack speed 0.83, projectile speed 1,200, sight 1,200, armor 40, MR 40.
  - Tower damage: vs minions = melee and caster die in 2 or 3 shots (`0.45 * minion max_hp`, siege `0.14`, super `0.07`), vs champions `160 * (1 + 0.4 * ramp)` with `ramp` 0..=3, incremented per consecutive shot on the same champion, reset on target change.
  - Targeting: spec section 6.3; the champion-aggro rule uses `last_champion_damage` (within 2 s, victim currently inside tower range).
  - `pub fn is_vulnerable(game: &Game, structure: UnitId) -> bool` per spec section 6.3; damage to invulnerable structures is ignored.
  - Barracks HP 3,000, respawn 240 s, emits `BarracksRespawned`. Core HP 5,000.
  - Fountain: allies inside `fountain_radius` regain 10% max HP and mana per second; enemies inside take 1,000 true damage per second.
  - Outcome: core destroyed sets `outcome` with the other team as winner and emits `GameOver`; both cores destroyed on the same tick is a draw. At `max_game_secs` the outcome is `TimeCap` with tiebreak: structures destroyed, then total gold earned (track `TeamStats { gold_earned, structures_destroyed, kills, ember_stacks }` in `Game::teams: [TeamStats; 2]`), then draw.
  - `Game::tick` does nothing once `outcome` is set.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn tower_shoots_minion_in_range() { /* enemy dummy minion at 700 from blue mid outer tower: hp drops within 2 s */ }
#[test] fn tower_switches_to_champion_hitting_ally_champion() { /* tower shooting a minion; enemy champion attacks a blue champion inside range: next shot targets the enemy champion */ }
#[test] fn tower_ramp_capped() { /* enemy champion with 0 armor standing in range, no minions: shot damage sequence 160, 224, 288, 352, 352 */ }
#[test] fn tower_order_enforced() { /* blue mid inner tower takes no damage while blue mid outer stands; after outer destroyed, inner takes damage */ }
#[test] fn barracks_core_tower_core_vulnerability_chain() { /* destroy in order and check is_vulnerable flips exactly as spec 6.3 */ }
#[test] fn barracks_respawn_after_240s() { /* destroy blue top barracks: event; after 240 s alive with full hp and BarracksRespawned event */ }
#[test] fn fountain_heals_and_kills() { /* blue champion at 50% in blue fountain: full within 5 s; red champion in blue fountain: dead within 1.5 s */ }
#[test] fn tower_kill_pays_each_member() { /* red champion lands last hit on blue outer tower: every red seat +150 gold */ }
#[test] fn tower_last_hit_gives_no_gold() { /* minion killed by tower near a red champion: champion gold unchanged */ }
#[test] fn core_destroyed_ends_game() { /* destroy red core: outcome winner Blue, CoreDestroyed; further ticks do not advance g.tick */ }
#[test] fn both_cores_same_tick_is_draw() { /* set both cores to 1 hp and apply lethal damage to both before one tick: winner None, CoreDestroyed */ }
#[test] fn time_cap_tiebreak() { /* config max_game_secs 10, blue destroyed one more structure: winner Blue, TimeCap */ }
```

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: towers, barracks, core, fountain, outcome` and push.**

---

### Task 7: Minion waves

**Files:**
- Create: `minions.rs`; Modify: `unit.rs` (`MinionState`), `game.rs`

**Interfaces:**
- Consumes: Tasks 4-6.
- Produces:
  - `pub enum MinionKind { Melee, Caster, Siege, Super }`; `MinionState { kind, lane: Lane, waypoint: usize, aggro_target: Option<UnitId>, leash_origin: Option<Vec2> }`
  - Schedule: first wave at 45 s, then every 30 s; wave `n` (0-based) adds a Siege when `n % 3 == 2` before 20:00 and `n % 2 == 1` from 20:00; plus one Super per wave while the opposing team's barracks in that lane is down. Spawn order within a wave: melee, then casters, then siege, then super.
  - Starting stats (builder may tune in Task 16): Melee HP 480, AD 12, range 110, AS 1.25; Caster HP 300, AD 24, range 550, AS 0.67, projectile; Siege HP 900, AD 40, range 300, AS 0.67, armor 30; Super HP 1,500, AD 120, range 170, AS 0.85, armor 30, MR 30. Move speed 325. Every 90 s of game time, +3% HP and +2% AD.
  - Targeting per spec section 6.4, acquisition 500, chase leash 800 from the point where the chase began, then return to the nearest lane waypoint ahead.
  - `cleanup_phase` removes dead minions; `Game::unit` returns `None` for removed ids.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn first_wave_at_45s() { let mut g = Game::new(GameConfig { spawn_jungle: false, spawn_objectives: false, ..Default::default() });
    g.advance(secs(45.0) - 1); assert_eq!(minion_count(&g), 0); g.advance(1); assert_eq!(minion_count(&g), 30); }
#[test] fn third_wave_has_siege() { /* after wave index 2 spawns at 1:45, count per lane per team in that wave == 6 */ }
#[test] fn siege_every_second_wave_after_20min() { /* unit-test the schedule function: wave_composition(n, game_secs) */ }
#[test] fn super_minion_when_enemy_barracks_down() { /* destroy red top barracks: next blue top wave has a Super */ }
#[test] fn waves_meet_in_mid() { /* by 1:40 at least one minion has died, and the first deaths are near the map centre (within 2,000) */ }
#[test] fn unopposed_wave_reaches_enemy_tower() { /* only blue waves (despawn red minions each tick): by 2:30 red mid outer tower hp < max */ }
#[test] fn minion_prioritizes_champion_aggro() { /* red champion hits blue champion next to blue casters: casters target the red champion within 0.5 s */ }
#[test] fn stale_minion_id_lookup_returns_none() { /* kill a minion, tick past cleanup: g.unit(id) is None; AttackUnit on it returns Err(InvalidTarget) */ }
```

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: minion waves and minion AI` and push.**

---

### Task 8: Ability framework, effect primitives, and Vesper

**Files:**
- Create: `abilities.rs`, `effects.rs`, `champions/vesper.rs`; Modify: `champions/mod.rs`, `combat.rs` (line projectiles), `orders.rs` (`Cast`, `LevelUp`), `unit.rs`

**Interfaces:**
- Consumes: Tasks 4-7.
- Produces (`abilities.rs`):
  - `pub enum Targeting { SelfCast, EnemyUnit, AllyChampion, Point }` (`AllyChampion` includes self)
  - `pub struct AbilityDef { pub name: &'static str, pub targeting: Targeting, pub range: f32, pub cooldown: [f32; 5], pub mana: [f32; 5] }` (R uses the first 3 entries)
  - `ChampionDef` gains `pub abilities: [AbilityDef; 4]`
  - Cast validation order: dead → `Dead`; stunned → `Disabled`; rank 0 → `NotLearned`; cooldown → `OnCooldown`; mana → `NotEnoughMana`; target checks (`InvalidTarget` for wrong team or kind, `OutOfRange` for unit targets beyond range). Point targets beyond range are clamped to max range along the direction; points outside the map are clamped into it.
  - Level-up rules: needs a skill point (`NoSkillPoint`); R only at levels 6, 11, 16 (rank ≤ 1, 2, 3); Q, W, E rank ≤ `ceil(level / 2)` and ≤ 5; otherwise `CannotLevelYet`.
- Produces (`effects.rs`): `pub(crate)` primitives, each unit-tested:
  - `start_dash(game, unit, to: Vec2, speed: f32, on_arrive: DashEnd)` (stops at walls via `advance_until_wall`; the unit cannot act while dashing)
  - line projectiles: `ProjectileKind::Line { dir: Vec2, remaining: f32, width: f32, hits: LineHits, damage: f32, dtype: DamageType, on_hit: OnHit }` with `pub enum LineHits { FirstEnemy, FirstEnemyChampion }`; a unit is hit when its distance to the segment travelled this tick is `<= width / 2 + radius`
  - zones: `pub struct Zone { pub team: Team, pub center: Vec2, pub radius: f32, pub starts_at: Tick, pub ends_at: Tick, pub pulse_every: Tick, pub next_pulse: Tick, pub effect: ZoneEffect, pub source: UnitId }` stored in `Game::zones`; `ZoneEffect` variants for damage plus optional CC, heal plus damage reduction
  - `apply_status(game, target, StatusKind, secs, source)`, `add_shield(game, target, amount, secs)`
- Vesper (spec section 6.7) implemented with these primitives. Per-rank numbers are the builder's call; tests use rank 1 values via `Balance::default().champion(ChampionKind::Vesper)`.

- [ ] **Step 1: Write failing tests**

```rust
#[test] fn cannot_cast_unlearned() { let mut g = sandbox(); /* Vesper is Seat(2) */
    assert_eq!(g.issue(Seat(2), Command::Act(Action::Cast { slot: Slot::Q, target: CastTarget::Point(Vec2::new(3000.0, 3000.0)) })), Err(Reject::NotLearned)); }
#[test] fn level_up_rules() { /* level 1: LevelUp(R) -> CannotLevelYet; LevelUp(Q) ok; second LevelUp -> NoSkillPoint;
    at level 3 with points: Q to rank 2 ok, Q to rank 3 -> CannotLevelYet; at level 6 R ok */ }
#[test] fn cooldown_and_mana_spent() { /* learn Q, cast: mana drops by mana[0]; immediate recast -> OnCooldown; after hasted cooldown it works */ }
#[test] fn haste_shortens_cooldown() { /* add Mods with ability_haste 100: ready_at - now == half the base cooldown in ticks */ }
#[test] fn stunned_cannot_cast() { /* Disabled */ }
#[test] fn arc_bolt_hits_first_enemy_in_line() { /* red dummy minion at 400, red champion at 800 on the same line: minion takes damage, champion does not */ }
#[test] fn arc_bolt_expires_at_range() { /* enemy at 1,200 on the line: untouched after 2 s */ }
#[test] fn gravity_well_stuns_after_delay() { /* enemy at the point: no damage before 0.75 s, damaged and stunned 1 s after */ }
#[test] fn blink_limits_and_walls() { /* blink to 1,000 away: moved exactly 400; blink into a wall: lands on a walkable point */ }
#[test] fn starfall_pulses_over_two_seconds() { /* enemy dummy in radius takes damage in several pulses; total equals the rank-1 total; none after 2 s */ }
#[test] fn ground_cast_clamped_to_range_and_map() { /* Gravity Well at 5,000 away lands at range 850; Point(-100, -100) clamps inside the map; no panic */ }
```

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: ability framework, effect primitives, Vesper` and push.**

---

### Task 9: Gravel, Thorn, Quill, Mender, and summoner spells

**Files:**
- Create: `champions/{gravel,thorn,quill,mender}.rs`; Modify: `champions/mod.rs`, `orders.rs` (`Flash`, `Smite`, `Heal`), `effects.rs` as needed

**Interfaces:**
- Consumes: Task 8.
- Produces: the four kits and three summoner spells exactly as spec section 6.7 describes. New `StatusKind` variants as needed (for example `EmpoweredAttack { bonus: f32, slow: f32, slow_secs: f32 }`) and new `OnHit` variants. Smite is usable only by the jungle seat (`NotAvailable` otherwise) and only on minions and monsters (`InvalidTarget` otherwise); Heal only by non-jungle seats.

- [ ] **Step 1: Write failing tests, one per ability and summoner, each asserting the effect the spec names**

`shatter_strike_empowers_next_attack_and_slows`, `stone_skin_shields_and_adds_armor`, `charge_dashes_and_stuns_first_champion`, `landslide_stuns_in_radius_after_delay`, `lunge_dashes_to_target_and_damages`, `bramble_damages_and_heals_more_vs_champions`, `hamstring_damages_and_slows`, `hunt_damage_scales_with_missing_hp` (same target at 100% and 30% HP: second hit larger), `volley_hits_everyone_in_rectangle_only`, `focus_raises_attack_speed_40pct_for_4s`, `tumble_dashes_300`, `longshot_passes_minions_hits_champion`, `bind_roots_first_enemy`, `mend_heals_ally_or_self`, `bulwark_shields_and_speeds_ally`, `sanctuary_heals_and_reduces_damage_taken_25pct`, `flash_moves_400_and_crosses_walls`, `flash_cooldown_300s`, `smite_only_jungler_only_monsters_and_minions`, `heal_heals_self_and_lowest_ally`, `dash_into_wall_stops_at_wall`, `dash_to_own_position_is_noop`.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: remaining champion kits and summoner spells` and push.**

---

### Task 10: Jungle camps and epic objectives

**Files:**
- Create: `jungle.rs`; Modify: `unit.rs` (`MonsterState`), `game.rs`, `economy.rs` (monster rewards), `events.rs` (if needed)

**Interfaces:**
- Consumes: Tasks 4-9.
- Produces:
  - `pub enum MonsterKind { HasteGuardian, FuryGuardian, Bat, Golem, Boar, Lizard, Ember, Titan }`; `MonsterState { kind, camp: Option<CampId>, home: Vec2, leash_target: Option<UnitId> }`
  - Camp timing: first spawn 75 s; small camps respawn 135 s after the last monster dies; buff camps 300 s.
  - Leash: a monster chases its attacker up to 700 from home, then returns home invulnerable and regenerates to full.
  - Buffs: `StatusKind::HasteBuff` (+20 ability haste, +50% mana regen, 120 s) and `StatusKind::FuryBuff` (attacks burn 3 s true damage and slow 10%, 120 s), given to the champion who lands the killing blow.
  - Ember: first spawn 300 s, respawn 300 s after death; kill adds one team stack up to 4; each stack is `+0.05 damage_dealt_pct` on every member of that team for the rest of the game.
  - Titan: first spawn 1,200 s, respawn 360 s; kill gives `StatusKind::TitanBlessing` for 180 s to living members (+30 AD, +45 AP, recall time halved); allied minions within 900 of a blessed champion get `damage_dealt_pct +0.5` and `damage_taken_pct -0.4`.
  - Rewards per spec section 6.9: small monsters 15 to 25 gold and 20 to 40 xp each, buff monsters 90 gold and 150 xp, Ember 50 gold and 200 xp to each member, Titan 300 gold and 400 xp to each member.
  - Events: `ObjectiveSpawned`, `ObjectiveKilled` (both announcements).
  - Monster stats are the builder's call: small camps soloable at level 1 by Thorn, buff camps soloable by Thorn with Smite, Ember needs about 3 champions before 10:00, Titan needs about 4 at 20:00.

- [ ] **Step 1: Write failing tests**

`camps_spawn_at_75s`, `small_camp_respawns_135s_after_clear`, `buff_camp_respawns_300s_after_clear`, `monster_fights_back`, `monster_leashes_and_resets`, `haste_buff_to_killer`, `fury_buff_attacks_burn_and_slow`, `ember_spawn_and_respawn_timing`, `ember_stacks_cap_at_4_and_raise_damage_5pct_each` (damage on a dummy with 0, 1, and 4 stacks: ratios 1.00, 1.05, 1.20), `titan_spawns_at_20min`, `titan_blessing_living_members_only`, `titan_blessing_halves_recall_and_buffs_minions`, `objective_rewards_each_member`, `objective_events_emitted`, and `thorn_solos_small_camp_at_level_1` (Thorn with ClearCamp on blue Bats survives and clears it). The last one depends on Task 13's ClearCamp; until then, drive Thorn with `AttackUnit` on each monster in turn.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: jungle camps, Ember, Titan` and push.**

---

### Task 11: Items and the shop

**Files:**
- Modify: `items.rs`, `orders.rs` (`Buy`, `Sell`, `UsePotion`), `champions/mod.rs` (item stats in effective stats)

**Interfaces:**
- Consumes: Tasks 4-5.
- Produces:
  - `pub enum ItemId { IronBlade, ApprenticeTome, QuickDagger, PaddedVest, WovenCloak, VitalityGem, ManaCrystal, Boots, Warcleaver, Stormbow, ArchmageStaff, FocusOrb, BastionPlate, NullMantle, SpiritCharm, HealthPotion, SentryWard }`
  - `pub struct ItemDef { pub name: &'static str, pub cost: f32, pub mods: StatMods, pub max_stack: u8 }`; `Balance.items: [ItemDef; 17]` with `Balance::item(&self, id) -> &ItemDef`; `pub const SHOP: [ItemId; 17]` (the catalog itself is a fixed rule; costs and stats are balance)
  - `pub struct ItemSlot { pub id: ItemId, pub count: u8 }`
  - Catalog: IronBlade +12 AD 400; ApprenticeTome +25 AP 435; QuickDagger +15% AS 300; PaddedVest +18 armor 300; WovenCloak +20 MR 400; VitalityGem +150 HP 400; ManaCrystal +250 mana 350; Boots +45 move speed 300; Warcleaver +50 AD +15 haste 3,000; Stormbow +25 AD +35% AS 2,800; ArchmageStaff +90 AP +15 haste 3,000; FocusOrb +60 AP +400 mana +20 haste 2,600; BastionPlate +400 HP +45 armor 2,800; NullMantle +350 HP +50 MR 2,800; SpiritCharm +250 HP +20 haste +3 mana regen 2,000; HealthPotion 50 (stack 5, restores 120 HP over 15 s via `UsePotion`); SentryWard 75 (stack 2, consumed by `PlaceWard { kind: Sentry }` in Task 12).
  - Rules: buy only inside own fountain radius or while dead (`NotInShop`); `NotEnoughGold`; `InventoryFull` when no slot and no stack room; Boots at most one (`InvalidTarget`); sell anywhere a buy is allowed for 70% of cost per unit (`NotOwned` if absent).

- [ ] **Step 1: Write failing tests**

`buy_in_fountain_only`, `buy_while_dead_allowed`, `not_enough_gold`, `inventory_full`, `boots_only_once`, `item_stats_apply_to_damage` (IronBlade raises a basic attack on a 0-armor dummy by 12), `sell_refunds_70pct`, `potion_heals_120_over_15s_and_stacks_to_5`.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: items and shop` and push.**

---

### Task 12: Vision, bushes, and wards

**Files:**
- Create: `vision.rs`; Modify: `unit.rs` (`WardState`), `orders.rs` (`PlaceWard`, visibility checks in `AttackUnit` and unit-target casts), `game.rs`, `combat.rs` (reveal on damage, wards take 1 HP per basic attack)

**Interfaces:**
- Consumes: Tasks 4-11.
- Produces:
  - `pub(crate) fn vision_phase(game: &mut Game)` sets `visible_to` per spec section 6.12: sight radii champion 1,100, minion 800, tower 1,200, stealth and sentry wards 900; monsters give none; walls block via `NavGrid::line_of_sight`; bush rule; `StatusKind::Revealed` (1 s, set when a champion in a bush damages an enemy champion) makes the unit visible to that champion's team; own-team units are always visible to their team; structures are always visible to both teams; neutral monsters are visible to a team only when in its vision.
  - `pub fn is_visible(game: &Game, team: Team, id: UnitId) -> bool`
  - Wards: `WardState { kind: WardKind, owner: Seat, expires_at: Option<Tick> }`; HP 3; stealth lasts 90 s; stealth charges 2, one recharged every 120 s; place range 600; at most 3 stealth per champion (placing a 4th removes the oldest) and 1 sentry (placing a 2nd removes the first); a stealth ward is visible to the enemy only inside an enemy sentry ward's 900 radius (line of sight still required); sentry wards are visible normally.
  - Orders against a unit the issuing team cannot see return `Reject::NotVisible`. An `AttackUnit` order ends (champion goes to `Hold`) once its target has been invisible for 20 ticks.

- [ ] **Step 1: Write failing tests**

`enemy_in_range_with_los_visible`, `wall_blocks_vision`, `bush_hides_unless_viewer_in_same_bush`, `ward_in_bush_reveals_bush`, `damage_from_bush_reveals_for_1s`, `monsters_give_no_vision`, `structures_always_visible`, `stealth_ward_hidden_unless_enemy_sentry_near`, `ward_charges_and_recharge`, `third_stealth_ward_limit_removes_oldest`, `one_sentry_per_champion`, `ward_dies_after_3_attacks`, `stealth_ward_expires_after_90s`, `place_ward_out_of_range_rejected`, `attack_not_visible_rejected`, `attack_order_drops_after_target_hidden_1s`, `vision_is_mirror_symmetric` (mirrored placements of a blue and a red champion give equal visibility results).

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: fog of war, bushes, wards` and push.**

---

### Task 13: Standing orders, recall, pings

**Files:**
- Modify: `controller.rs` (all standing orders), `orders.rs` (`Recall`, `Ping`, every remaining `NotImplemented`), `game.rs` (`pings`)

**Interfaces:**
- Consumes: Tasks 4-12.
- Produces:
  - Behaviour for every `StandingOrder` per spec section 7.2. Completion: `MoveTo` and `ClearCamp` (camp empty) and `TakeObjective` (objective dead) switch the order to `Hold`; others persist until replaced or invalid.
  - `Farm(lane)`: frontline = position of the allied minion closest to the enemy base in that lane, else the lane's outermost standing allied tower; stand 150 to 350 behind it; last-hit enemy minions whose HP will drop below one basic attack (account for projectile travel); never stand inside a standing enemy tower's range unless an allied minion is closer to that tower.
  - `Push(lane)`: Farm plus attacking vulnerable enemy structures when an allied minion is within the structure's range.
  - `Follow(seat)`: stay within 300 to 450 of the ally; attack the ally's current attack target.
  - `Retreat`: path to the nearest standing allied tower, then the fountain.
  - `Recall`: channel 8 s (4 s with TitanBlessing), cancelled by taking damage, by any new standing order other than `Hold`, by casts, or by attacking; on completion, teleport to the fountain and set `Hold`. While recalling the champion holds still.
  - `Ping { pos, kind }`: stored as `Ping { seat, pos, kind, tick }` in `Game::pings`; visible only to the pinger's team (Task 14).
  - Dead champions: `Buy`, `Sell`, `LevelUp` allowed; every other command `Reject::Dead`.
  - `issue` never returns `NotImplemented` after this task; remove the variant.

- [ ] **Step 1: Write failing tests**

`move_to_wall_or_offmap_goes_to_nearest_walkable`, `attack_move_engages_enemy_on_route`, `hold_attacks_in_range_without_moving`, `farm_last_hits_most_minions` (Quill alone in bot lane with waves running for 3 minutes, no enemy champions: at least 70% of red minions that died within 1,000 of Quill were her kills), `farm_avoids_enemy_tower_without_minion_cover` (no tower shots taken by a farming champion over 3 minutes), `push_takes_outer_tower_unopposed` (Gravel pushing top with waves and no enemies: red top outer tower destroyed before 6:00), `clear_camp_clears_and_holds`, `take_objective_smites_at_threshold` (Thorn at level 9 with two allies on Ember: Smite cast when Ember's HP ≤ smite damage, Ember dies, the kill is Thorn's), `follow_stays_near_ally`, `retreat_reaches_fountain`, `recall_completes_in_8s`, `recall_cancelled_by_damage`, `ping_recorded_for_team`, `dead_champion_command_rules`.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: standing orders, recall, pings` and push.**

---

### Task 14: Observations

**Files:**
- Create: `observe.rs`

**Interfaces:**
- Consumes: Tasks 4-13.
- Produces:
  - `impl Game { pub fn observe(&self, seat: Seat, since: Tick) -> SeatObservation }`
  - `pub struct SeatObservation { pub seat: Seat, pub tick: Tick, pub game_secs: f32, pub me: SelfView, pub allies: Vec<AllyView>, pub enemies: Vec<EnemyChampionView>, pub units: Vec<UnitView>, pub structures: Vec<StructureView>, pub objectives: Vec<ObjectiveView>, pub score: ScoreView, pub announcements: Vec<(Tick, Event)>, pub pings: Vec<Ping> }`
  - `SelfView`: everything in spec section 7.3 for the seat's own champion, including `order: StandingOrder`, `cooldowns_secs: [f32; 4]`, `ranks`, `flash_cd_secs`, `spell_cd_secs`, `items`, `gold`, `xp`, `level`, `skill_points`, `ward_charges`, `statuses`, `recall_secs_left: Option<f32>`, `respawn_secs: Option<f32>`, `nearest_landmark: String`.
  - `AllyView`: seat, champion, pos, hp, max_hp, mana, level, items, `r_cd_secs`, `flash_cd_secs`, `spell_cd_secs`, `respawn_secs`, `nearest_landmark`. No order, no notes.
  - `EnemyChampionView`: seat, champion, id, pos, hp, max_hp, mana, level, items, visible statuses, `nearest_landmark`. Only currently visible enemies.
  - `UnitView`: id, team (`Option<Team>`), kind summary (`Minion(MinionKind, Lane)`, `Monster(MonsterKind)`, `Ward(WardKind)`), pos, hp, max_hp. Own-team minions and wards plus visible enemy and neutral units.
  - `StructureView`: id, team, kind, pos, hp, max_hp, alive, vulnerable, `respawn_secs` (barracks).
  - `ObjectiveView`: objective, alive, `respawn_secs: Option<f32>`; `ScoreView`: per team kills, structures destroyed, ember stacks, `titan_blessing_secs` for own team only.
  - `announcements`: events since `since` where `is_announcement()`; `pings`: own team's pings since `since`.

- [ ] **Step 1: Write failing tests**

`observation_hides_invisible_enemies`, `observation_shows_visible_enemy`, `allies_have_no_order_field` (compile-level: build an `AllyView` in the test and pattern-match its fields exhaustively), `structures_and_objectives_always_present` (30 structures, 2 objectives even in full fog), `announcements_filtered_by_since`, `pings_team_only`, `self_view_cooldowns_in_seconds`, `nearest_landmark_in_fountain_is_fountain`.

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: seat observations` and push.**

---

### Task 15: Scripted bots

**Files:**
- Create: `bots/mod.rs`, `bots/{laner,jungler,support}.rs`

**Interfaces:**
- Consumes: Tasks 4-14 (only `SeatObservation`, `MapData`, `Command`; bots never read `Game` directly).
- Produces:
  - `pub struct ScriptedBot` with `pub fn new(seat: Seat, seed: u64) -> ScriptedBot` and `pub fn decide(&mut self, obs: &SeatObservation, map: &MapData) -> Vec<Command>`.
  - Each bot owns `Rng::new(seed ^ (seat.0 as u64 + 1) * 0x9E37_79B9_7F4A_7C15)` and uses it for small timing jitters (recall threshold, roam choice, objective call delay) so mirrored bots do not play identical mirrored games.
  - `pub fn run_bot_match(config: GameConfig, decide_every_ticks: u32) -> Game`: all ten seats are bots; each seat decides every `decide_every_ticks`, staggered by seat index; runs until `outcome` is set.
  - Behaviour per spec section 9. Builds: fixed per champion from `SHOP`. Auto-level by a fixed order per champion with `LevelUp`.

- [ ] **Step 1: Write failing tests**

`laners_reach_lane_by_90s`, `jungler_clears_first_camp_by_150s`, `support_stays_near_bot_laner` (median distance under 1,200 between 2:00 and 10:00), `bots_spend_gold_by_10min`, `bots_level_abilities` (no unspent points longer than 10 s in the first 15 minutes), `bot_reject_rate_under_5pct` (count `Err` results from `issue` over a 15-minute game).

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.** - [ ] **Step 4: Full check passes.**
- [ ] **Step 5: Commit `feat: scripted bots` and push.**

---

### Task 16: Metrics, stats, tuner, and the remaining CLI

**Files:**
- Create: `crates/moba-core/src/metrics.rs`, `crates/moba-cli/src/stats.rs`, `crates/moba-cli/src/tune.rs`
- Modify: `crates/moba-core/src/bots/mod.rs` (observer hook), `crates/moba-cli/src/{main.rs,render.rs}`

**Interfaces:**
- Consumes: everything before.
- Produces (`bots/mod.rs`): `pub fn run_bot_match_with(config: GameConfig, decide_every_ticks: u32, on_tick: &mut dyn FnMut(&Game)) -> Game`; `run_bot_match` calls it with a no-op.
- Produces (`metrics.rs`):
  - `pub struct MatchMetrics { pub seed: u64, pub balance_version: u32, pub winner: Option<Team>, pub reason: EndReason, pub duration_secs: f32, pub gpm: [f32; 10], pub level_at: [[u8; 3]; 10], pub first_big_item_secs: [Option<f32>; 10], pub kill_ttk_secs: Vec<f32>, pub first_outer_tower_secs: Option<f32>, pub gold_leader_at_15: Option<Team> }`
    - `level_at[seat]` holds levels at 6, 16, and 35 minutes (the last level reached if the game ended earlier).
    - `first_big_item_secs`: first purchase of an item costing at least 2,500.
    - `kill_ttk_secs`: for each champion kill, seconds from the start of the victim's current engagement (first enemy-champion damage after a gap of more than 3 s without any) to death.
  - `pub fn collect_metrics(config: GameConfig, decide_every_ticks: u32) -> MatchMetrics`
  - `pub struct MetricsSummary` with one field per row of spec section 6.13, plus `pub fn summarize(runs: &[MatchMetrics]) -> MetricsSummary` and `pub fn target_misses(s: &MetricsSummary) -> Vec<String>` (one human-readable line per target missed; empty when all met). The target ranges are copied from spec section 6.13 into a `pub const TARGETS` table in this file.
  - `pub fn duel_ttk_secs(balance: &Balance, champ: ChampionKind, level: u8) -> f32`: two copies of the champion at the given level, no items, facing each other 400 apart on open ground in a sandbox game, both with `AttackUnit` on the other casting every learned ability (skill points spent by the champion's default order); returns seconds until the first death (cap 60).
- Produces (CLI):
  - `moba run --seed N [--decide-every 10]`: winner, end reason, duration, per-seat table (K/D/A, minion kills, gold, level).
  - `moba stats --games N [--seed-start S] [--decide-every 10]`: runs games in parallel with `std::thread::scope` (one game per thread at a time, `available_parallelism` threads), prints the `MetricsSummary` table against the targets, each duel time-to-kill at level 6, and the target misses. Exit code 1 if any target is missed.
  - `moba tune --games-per-eval N --iters K`: coordinate search over a fixed list of knobs (each knob: name, getter and setter on `Balance`, min, max, step), objective = sum over targets of normalized distance outside the target range, each evaluation runs `N` games in parallel; prints the best knob values found and the summary at the best point. Starting knob list: minion gold (all four), passive gold, experience base and step, item cost multiplier, champion HP growth multiplier, champion AD growth multiplier, tower HP, tower damage to champions, minion HP growth, respawn base and per-level.
  - `moba render-state --seed N --at SECS --out state.svg`: runs a bot match to that time and draws units, Blue's fog of war, wards, and HP bars over `render_map_svg`.
  - `moba bench --games 5`: ticks per second and seconds per game.

- [ ] **Step 1: Write failing tests**

```rust
// metrics.rs
#[test] fn summarize_computes_medians_and_rates() { /* three hand-built MatchMetrics: check median duration, blue win rate, core-destroyed fraction, comeback rate */ }
#[test] fn target_misses_names_each_missed_target() { /* summary with game length 50 min: misses contains a line mentioning "game length" */ }
#[test] fn duel_ttk_is_finite_and_capped() { let b = Balance::default(); let t = duel_ttk_secs(&b, ChampionKind::Gravel, 6); assert!(t > 0.0 && t <= 60.0); }
#[test] fn collect_metrics_short_game() { /* config with max_game_secs 600: reason TimeCap, duration 600, gpm all > 0, level_at[_][0] >= 1 */ }
```
Plus `moba-cli` tests: `tune_objective_zero_inside_targets`, `tune_knob_setters_round_trip` (set then get returns the value for every knob).

- [ ] **Step 2: Run; expect failures.** - [ ] **Step 3: Implement.**
- [ ] **Step 4: Render a state at 900 s to `target/render/state.png` with `rsvg-convert` and check it visually: units on lanes, fog drawn for Blue, wards visible, HP bars aligned, nothing overlapping wrongly.**
- [ ] **Step 5: Run the full check command; expect pass.**
- [ ] **Step 6: Commit `feat: metrics, stats, tuner, run, render-state, bench` and push.**

---

### Task 17: Tune to targets, full-game tests, README

**Files:**
- Create: `crates/moba-core/tests/full_game.rs`, `README.md`, `docs/balance-log.md`
- Modify: `balance.rs` defaults, bot logic, and any module where tuning exposes a bug

**Interfaces:**
- Consumes: everything.

- [ ] **Step 1: Write the integration tests**

```rust
#[test] fn same_seed_same_hashes() { /* two run-throughs to 300 s with bots deciding every 10 ticks: state_hash equal every 100 ticks */ }
#[test] fn different_seeds_diverge() { /* seeds 1 and 2: hashes differ by 300 s */ }
#[test] #[ignore] fn bot_games_hit_targets() { /* release only: summarize(collect_metrics for seeds 1..=40); assert!(target_misses(&s).is_empty(), "{:#?}", misses) */ }
#[test] #[ignore] fn duels_hit_target() { /* release only: duel_ttk_secs for every champion at level 6 within 6..=12 s */ }
#[test] #[ignore] fn bot_game_is_fast() { /* release only: one full game simulates in under 2 s of wall-clock time */ }
```

- [ ] **Step 2: Run `cargo run --release -p moba-cli -- stats --games 40`; record the misses.**
- [ ] **Step 3: Tune.** Derive first-pass values on paper from the targets (gold per minute from wave value and passive income, item costs from gold curve, HP and damage growth from duel time-to-kill), then use `moba tune` for the rest. Fix bot behaviour where a miss comes from bots playing badly rather than from numbers (for example games stalling because bots never push). Fix bugs at their source with a regression test in the owning module. Bump `Balance.version` once at the end. Record each round (what missed, what changed, result) in `docs/balance-log.md`, one sentence per line.
- [ ] **Step 4: Write `README.md`: what the project is, how to build, the CLI commands, a short rules summary pointing at the spec, and the balance workflow. One sentence per line.**
- [ ] **Step 5: Run the full check command, `cargo test --release -- --ignored --skip bench_`, and `cargo test --release -- --ignored bench_ --test-threads 1`; expect pass.**
- [ ] **Step 6: Commit `feat: tuned balance, full-game tests, README` and push.**
