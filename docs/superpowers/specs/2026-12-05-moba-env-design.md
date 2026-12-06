# moba-env design

Date: 2026-12-05
Status: approved direction, first version of the written design

## 1. Intent

moba-env is a 5v5 MOBA built as a reinforcement-learning environment and benchmark.
It tests two things at once: individual play in lane (micro) and team play under fog of war (macro), meaning communication, rotations, objective calls, and vision control.
The first commercial use is traction: a public leaderboard where language models from different families (Qwen and others) play each other, with the results streamed and published.
Longer term it is sold to labs as a training environment for multi-agent coordination under partial information, with a verifiable reward (win or loss).

The game has the strategic shape of the genre's best-known games (three lanes, jungle, river objectives, towers, minion waves, five roles), with an original map, original champions, original names, and original numbers.
It is not a copy of any existing game.

## 2. Goals, non-goals, anti-goals

### Goals

- A complete, playable 5v5 game: three lanes, two jungles, river, two epic objectives, towers, barracks, cores, minion waves, five roles, fog of war, bushes, wards, gold, experience, levels, items.
- A headless simulation that is deterministic given a seed and the stream of orders.
- One action model (orders) usable by both language-model agents (one decision every few game seconds) and RL policies (orders every few ticks).
- A language-model harness that runs full matches between any models behind an OpenAI-compatible endpoint, with team chat, and records results, transcripts, and replays.
- Scripted bots for every role, used for testing, baselines, and as a fixed reference on the leaderboard.
- Fair comparisons: every model gets the same scaffold, the same observation format, and both sides of the map across a series.

### Non-goals for this version

- A graphical client for human play.
- A replay viewer (planned for milestone 3, see section 12).
- Tensor observations and a flat action space for deep RL (planned later; the order system is designed so this maps on cleanly).
- Champion draft or pick phase; v1 is a mirror match with one fixed champion per role.
- Item recipes, item actives (other than consumables), champion passives, critical strikes, life steal.
- Unit-to-unit collision (units may overlap; terrain still blocks movement).
- Event-triggered early decisions for language-model agents (every agent decides on a fixed cadence in v1).
- Elo or leaderboard tooling (milestone 3).

### Anti-goals

These would make the project a failure even if the code works.

- Matches where the stronger model does not reliably win, or where the win-rate gap comes from scaffold quirks or parsing luck instead of decisions.
- A game where communication makes no measurable difference (see section 10, validation).
- Nondeterminism: a replay or seed that cannot reproduce a match.
- A scaffold that quietly plays the game for the model (the low-level controller must execute orders competently, but every strategic choice is the agent's).
- Copied assets, map geometry, names, or champion kits from an existing game.

## 3. Constraints

- Language-model calls take hundreds of milliseconds to seconds, so the simulation pauses while agents decide.
- Model spend is not a constraint for now (user decision): prompts and observations can be as rich as decisions need.
  For scale, at one decision every 4 game seconds, a 30-minute game is about 450 decisions per agent and about 4,500 model calls per match.
  Games should still naturally end in roughly 20 to 35 minutes, with a hard cap, to keep match wall-clock time reasonable.
- First model families to support: Qwen and Thinking Machines' Inkling, both reachable through OpenAI-compatible endpoints (OpenRouter, Together, Fireworks, Modal, self-hosted vLLM or SGLang).
- The engine must be fast enough for future self-play RL: target a full 30-minute scripted 5v5 game in under 2 seconds single-threaded on a laptop, release build.
- Toolchain available: Rust 1.94, Python 3.15, uv, maturin (via uv).
- The repository is private (`danielk927/moba-env`) for now.

## 4. Approaches considered

### A. Rust simulation core with Python bindings (chosen)

The game runs in a Rust crate.
A thin PyO3 extension exposes it to Python, where the environment API, the language-model harness, and the match runner live.
Fast enough for self-play RL later, deterministic by construction, strongly typed game logic.
Cost: a two-language build (cargo plus maturin).

### B. Pure Python simulation

Fastest to write and easiest for researchers to read.
Too slow for self-play RL at scale (millions of games), which is part of the long-term business.
Rejected because the engine would need a rewrite later.

### C. An existing game engine (Godot, Unity ML-Agents)

Visuals for free.
Poor headless throughput, weak determinism guarantees, heavy dependencies, hard to run thousands of instances in parallel.
Rejected.

The user approved approach A.

## 5. Architecture and repository layout

```
moba-env/
  Cargo.toml                 workspace
  crates/
    moba-core/               the simulation (library, no I/O)
    moba-cli/                binary: run scripted matches, render map/state as SVG, benchmark
    moba-py/                 PyO3 extension module, built with maturin
  python/
    moba_env/                Python package
      env.py                 MobaEnv: reset/step over the Rust core
      llm/                   harness: prompts, observation rendering, action schema, adapters, match runner
  matches/                   example match configs
  docs/
```

`moba-core` has no file, network, or clock access.
Everything outside the rules of the game (prompts, model calls, file output) lives in Python or the CLI.

## 6. Game rules

All numbers below are starting values.
They will be tuned with scripted-bot games so matches land in the 20 to 35 minute range and no role is useless.
The builder may change any number; the shapes and rules are the decisions.

### 6.1 Time

- Fixed tick rate: 20 ticks per second.
- Game time starts at 0:00 when the match starts; champions spawn in their fountain.
- Hard cap: 40:00 by default (configurable).
  At the cap the match is truncated and decided by tiebreak: more structures destroyed, then more total team gold earned (in whole gold), then a draw.

### 6.2 Map

- Square, 12,000 by 12,000 units, origin bottom-left, y up.
- Blue base in the bottom-left corner, Red base in the top-right corner.
- Everything is defined once for Blue and reflected across the anti-diagonal for Red: `red(x, y) = (12000 - y, 12000 - x)`.
  This keeps top lane on top and bot lane on bottom for both teams, and objects on the anti-diagonal (the river centre and both epic objective pits) map onto themselves.
- Lanes:
  - top lane runs up the left edge and along the top edge
  - mid lane runs along the main diagonal
  - bot lane runs along the bottom edge and up the right edge
- River: a band along the anti-diagonal, crossing mid lane at the map centre.
- Epic objective pits on the river: the Titan pit in the upper river (between top and mid), the Ember pit in the lower river (between mid and bot).
- Jungles: each team owns two quadrants between its lanes and the river (Blue: west quadrant between top and mid, south quadrant between mid and bot; Red: the reflections).
- Terrain: walls rasterized onto a navigation grid with 50-unit cells (240 by 240).
  Walls must create jungle corridors, chokepoints at jungle entrances, and pit walls with two or three openings each.
- Bushes: about eight per side, plus shared river bushes.
  Required placements by role, not by coordinate: bushes beside both side lanes near the outer towers, bushes at river entrances on each side of mid, bushes near each epic pit, bushes at key jungle chokes.
- Landmarks: named regions and points (lanes, every structure, jungle quadrants, every camp, river halves, pits, bases).
  The engine can name the landmark nearest any point and give a point for any landmark name.
  Language-model observations and orders use these names.

### 6.3 Structures

- Per lane per team: outer tower, inner tower, base tower, barracks.
  Per team: two core towers in front of the core, and the core.
- Towers must be destroyed in order along a lane (outer, then inner, then base); a tower is invulnerable while the previous tower in its lane stands.
- A barracks is vulnerable once its lane's base tower is down.
  When a team's barracks in a lane is destroyed, the other team's waves in that lane each add one super minion.
  Barracks respawn after 4:00.
- Core towers are vulnerable once any barracks of their team is down.
  The core is vulnerable once both core towers are down.
  Destroying the enemy core wins.
- Towers: 3,500 HP (core towers 3,000), attack range 775, sight 1,200, homing shots, 0.83 attacks per second.
  Damage to minions is high (melee and caster minions die in 2 to 3 shots).
  Damage to champions starts at about 160 and rises 40% per consecutive shot on the same champion, capped at +120%.
- Tower targeting: an enemy champion that damaged an allied champion inside tower range in the last 2 seconds takes priority over any current target; otherwise keep the current target while valid; when choosing anew, prefer the nearest enemy minion, then the nearest enemy champion.
- Fountain: inside a team's fountain radius, allied champions regain 10% of max HP and mana per second; enemies take lethal damage within about 1 second.
  Items can be bought only inside the fountain radius or while dead.

### 6.4 Minion waves

- First wave spawns at 0:45, then every 30 seconds, in all three lanes for both teams.
- A wave is 3 melee and 2 casters.
  Every 3rd wave adds a siege minion; from 20:00, every 2nd wave.
  Plus one super minion while the enemy's barracks in that lane is down.
- Minions walk lane waypoints, acquire targets within 500 units, and return to the lane afterward.
- Minion targeting: an enemy champion that damaged an allied champion within 600 units in the last 2 seconds, then the nearest enemy minion, then the nearest enemy champion, then the nearest vulnerable structure.
- Minion stats grow slowly with game time so late waves are not trivial.

### 6.5 Jungle

- Per team, two buff camps and four small camps:
  - Haste camp (west quadrant for Blue): one large monster; the killer gets a 120-second buff with +20 ability haste and +50% mana regeneration.
  - Fury camp (south quadrant for Blue): one large monster; the killer gets a 120-second buff where basic attacks burn (true damage over 3 seconds) and slow 10%.
  - Small camps: Bats (4 small monsters) and Golem (1 monster) in the west quadrant; Boars (3) and Lizards (2) in the south quadrant.
- First spawn at 1:15.
  Small camps respawn 2:15 after being cleared, buff camps 5:00.
- Monsters fight back when attacked, chase within a leash radius, then reset to their camp and regenerate fully.
- Monsters grant no vision to anyone.

### 6.6 Epic objectives

- Ember (lower river pit): first spawn at 5:00, respawns 5:00 after it dies.
  Each kill gives the killing team one permanent stack of +5% damage dealt, up to 4 stacks; kills beyond 4 still give gold and experience.
- Titan (upper river pit): first spawn at 20:00, respawns 6:00 after it dies.
  Killing it gives every living member of the killing team the Titan blessing for 180 seconds: +30 attack damage, +45 ability power, recall time halved, and allied minions within 900 units take 40% less damage and deal 50% more damage.
- Both are strong melee monsters that need several champions early on.
  Their alive or dead state and respawn timers are public to both teams.
  The kill is announced to both teams.

### 6.7 Champions and roles

v1 is a mirror match: both teams field the same five champions, one per role, assigned by seat.
This removes draft variance from model comparisons.

Every champion has a basic attack, four abilities (Q, W, E, R), Flash, and one role summoner spell.
Abilities have ranks: Q, W, E up to rank 5; R up to rank 3, learnable at levels 6, 11, and 16.
Each level grants one skill point.
Abilities cost mana and scale with attack damage or ability power as noted.
The builder sets per-rank numbers.

**Gravel - top, melee bruiser.**
HP 650, AD 64, armor 34, MR 32, attack speed 0.65, range 175, move speed 345.
- Q Shatter Strike: the next basic attack within 4 seconds deals bonus physical damage and slows 30% for 1.5 seconds.
- W Stone Skin: shield for 3 seconds plus bonus armor.
- E Charge: dash up to 450 toward a point; the first enemy champion touched takes damage and is stunned 0.75 seconds.
- R Landslide: after a 0.5-second delay, damage and stun 1 second to enemies within 350 of Gravel.

**Thorn - jungle, melee skirmisher.**
HP 620, AD 66, armor 32, MR 32, attack speed 0.68, range 150, move speed 350.
- Q Lunge: dash to an enemy unit within 500 and damage it.
- W Bramble: damage enemies within 300; heal for each unit hit, more for champions and monsters.
- E Hamstring: targeted, range 300, damage plus 40% slow for 2 seconds.
- R Hunt: leap to an enemy champion within 900; damage scales with the target's missing HP.

**Vesper - mid, ranged mage.**
HP 560, AD 52, armor 22, MR 30, attack speed 0.625, range 525, move speed 335, mana 500.
- Q Arc Bolt: line skillshot, range 1,000, width 70, speed 1,600; the first enemy hit takes magic damage.
- W Gravity Well: ground-targeted, range 850, radius 225; after 0.75 seconds, magic damage and stun 1 second.
- E Blink: teleport up to 400 to a walkable point.
- R Starfall: ground-targeted, range 900, radius 350; magic damage in pulses over 2 seconds.

**Quill - bot, ranged marksman.**
HP 590, AD 60, armor 25, MR 30, attack speed 0.66, range 600, move speed 330.
- Q Volley: physical damage to all enemies in a 600-long, 250-wide rectangle toward a point.
- W Focus: +40% attack speed for 4 seconds.
- E Tumble: dash 300 toward a point.
- R Longshot: line skillshot, range 3,000, width 120, speed 2,000; passes through minions and hits the first enemy champion for heavy physical damage.

**Mender - support, ranged enchanter.**
HP 570, AD 50, armor 26, MR 30, attack speed 0.625, range 550, move speed 335.
- Q Bind: line skillshot, range 900, width 70, speed 1,200; the first enemy hit takes magic damage and is rooted 1.5 seconds.
- W Mend: heal an allied champion (or self) within 700.
- E Bulwark: shield an allied champion within 700 for 2.5 seconds and give 20% move speed.
- R Sanctuary: a zone of radius 400 within range 700 for 3 seconds; allies inside heal over time and take 25% less damage.

**Summoner spells.**
- Flash (everyone): blink up to 400 toward a point, 300-second cooldown; crosses walls; if the destination is a wall, land at the nearest walkable point along the line back toward the caster.
- Smite (jungle): 450 true damage to a monster or minion within 500, rising with level, 60-second cooldown.
- Heal (all other roles): heal self and the lowest-HP allied champion within 800, 240-second cooldown.

**Stats and growth.**
Each champion gains HP, AD, armor, MR, and attack speed per level (the builder sets growth values).
Levels run 1 to 18.

### 6.8 Combat

- Damage types: physical (reduced by armor), magic (reduced by MR), true (not reduced).
  Reduction multiplier: `100 / (100 + resist)` for resist at least 0.
- Ability haste: cooldown multiplier `100 / (100 + haste)`.
- Basic attacks have a windup (25% of the attack period); a new order during the windup cancels the attack.
  Melee attacks land at the end of the windup; ranged attacks launch a homing projectile (speed about 2,000).
- Crowd control: slow (reduce move speed), root (cannot move), stun (cannot move, attack, or cast).
  Dashes stop at walls.
- Shields absorb damage before HP.

### 6.9 Economy and experience

- Starting gold 500; passive income 2 gold per second from 1:00.
- Gold for the champion who lands the killing blow on a minion: melee 21, caster 14, siege 60, super 60.
- Champion kill: 300 gold to the killer; 150 split among assisting champions (those who damaged the victim in the last 10 seconds).
- Tower destroyed: 150 gold to every member of the destroying team; barracks 50 each.
- Monsters: small camps 15 to 25 gold per monster; buff camps 90; Ember 50 to each member of the killing team; Titan 300 to each member.
- Experience from minions is shared among enemy champions within 1,400 units of the death; champion kills give experience scaled by the victim's level.
- Levels 1 to 18; experience to next level grows linearly (the builder sets values so laners reach about level 6 by 6:00 and level 11 by 16:00).

### 6.10 Items

- Six slots.
  Flat items with no recipes in v1: about 15 items covering attack damage, ability power, attack speed, armor, MR, HP, mana, ability haste, and move speed (boots, one pair only), at costs from 300 to 3,000.
- Consumables: Health Potion (50 gold, restores 120 HP over 15 seconds) and Sentry Ward (75 gold, see vision).
- Buy only in the fountain or while dead.
  Sell for 70% of cost.

### 6.11 Death, recall, respawn

- Respawn time: `4 + 2.5 * level` seconds, plus 1% per minute of game time past 15:00.
- Recall: 8-second channel (4 seconds with the Titan blessing), then teleport to the fountain.
  Taking damage, moving, attacking, or casting cancels it.

### 6.12 Vision and fog of war

- Sight radius: champions 1,100, minions 800, towers 1,200, stealth wards 900, sentry wards 900.
  Monsters grant no vision.
- An enemy unit is visible to a team if some allied vision source is within its sight radius, has line of sight (walls block it; tested by walking the navigation grid along the line), and the bush rule allows it.
- Bush rule: a unit standing in a bush is visible only to vision sources inside the same bush.
  A champion in a bush that damages an enemy champion is revealed to that champion's team for 1 second.
- Stealth wards: each champion has a built-in trinket with 2 charges, recharging one charge every 120 seconds; place range 600; wards last 90 seconds; at most 3 per champion on the map.
  Stealth wards are invisible to the enemy unless inside an enemy sentry ward's radius.
- Sentry wards: bought, visible to the enemy, last until killed, at most 1 per champion on the map, and reveal enemy stealth wards within 900.
- Wards have 3 hit points; each basic attack removes one.
- Always visible to both teams: structures (position and HP), epic objective state and timers, and announcements (champion kills, structure kills, epic objective kills).
- Not visible unless in vision: enemy champions, enemy minions, enemy wards, jungle camp state.

### 6.13 Balance and pacing targets

Numbers are not picked one at a time.
They are derived from these targets and then tuned by simulation.
Because agents decide every few seconds, fights must last several decision windows; time-to-kill is deliberately longer than in the genre's human-played games.

| Metric | Target |
|---|---|
| Game length | median 25 to 35 minutes; at least 80% of games end by core destruction |
| Side balance | Blue wins 40% to 60% over 40 or more games |
| Laner level at 6 / 16 / 35 minutes | about 6 / 11 / 18 (median within 1) |
| Gold per minute | laners 300 to 400, jungle 280 to 360, support 200 to 280 |
| First item costing 2,500 or more | median 9 to 13 minutes |
| Mirror 1v1 duel at level 6, no items, all abilities used | 6 to 12 seconds to kill |
| Median time-to-kill for champion kills in games | 6 to 15 seconds |
| First outer tower destroyed | median 10 to 16 minutes |
| Team ahead in gold at 15 minutes loses | 15% to 35% of games |

Every tunable number lives in one versioned balance definition that can be overridden at runtime.
A metrics command runs many bot games and reports each metric above; an automatic tuner searches chosen numbers to hit the targets.
Targets are first met with scripted bots, then re-checked with language-model matches (milestone 2) and, later, self-play agents, which are more likely to find degenerate strategies.
Every match result records the balance version it was played on.

## 7. Agent interface

### 7.1 Seats and roles

Ten seats: Blue top, jungle, mid, bot, support, then Red in the same order.
Seat determines role and champion.

### 7.2 Orders

Every champion has one standing order, plus any number of immediate actions issued on a decision.
Both language-model agents and RL policies use this same set; they differ only in how often they issue orders.

Standing orders (the low-level controller carries these out every tick until replaced or finished):
- `Hold`: stay; attack enemies that come within attack range.
- `MoveTo(point)`: path to a point.
- `AttackUnit(target, cast=[abilities])`: chase and attack a visible enemy until it dies or has been out of vision for 1 second; cast the listed abilities on it whenever ready and in range (skillshots aim at the target's current position).
  The list names each ability at most once; a longer or repeating list is rejected.
- `AttackMove(point)`: move toward a point, fighting enemies met within 700 units on the way.
- `Farm(lane)`: go to the lane's frontline, last-hit enemy minions, stay behind allied minions, and avoid taking tower shots when no allied minions are tanking.
  It never retreats from champions on its own; that is the agent's call.
- `Push(lane)`: like Farm, but also attacks enemy structures when allied minions are tanking.
- `ClearCamp(camp)`: path to a jungle camp and fight until it is cleared.
- `TakeObjective(titan | ember)`: fight the epic monster; if the champion has Smite, smite when the monster is within Smite's damage.
- `Follow(ally)`: stay near an allied champion and attack what it attacks.
- `Retreat`: path to the nearest allied tower closer to the fountain than the champion is, then to the fountain (straight to the fountain when there is none).

Immediate actions:
- `Cast(ability, target unit | point | none)`
- `Flash(point)`, `Smite(target)`, `Heal`
- `Recall`
- `Buy(item)`, `Sell(item)`, `UsePotion`
- `LevelUp(ability)`; if a champion has unspent points when a decision ends, the harness may auto-level by the champion's default order
- `PlaceWard(point, kind)`
- `Ping(point, kind)`: a map marker shown to teammates (kinds: danger, on-my-way, assist, objective)

Invalid orders (unknown target, not visible, out of range for an immediate cast, not enough gold, ability not learned or on cooldown) are rejected with a reason; the champion keeps its previous standing order.
Rejections are counted per seat.

### 7.3 Observations

The engine produces a team observation (everything the team can see) and filters it per seat:
- game time, score (kills, structures, epic objective stacks and blessing timers)
- the seat's own champion in full: position, HP, mana, stats, level, experience, skill points, ability ranks and cooldowns, summoner cooldowns, items, gold, ward charges, current standing order, buffs and debuffs, recall state, respawn timer
- allied champions: position, HP, mana, level, items, R and summoner spell cooldowns, alive or respawn timer (not their standing order or notes)
- visible enemy champions: position, HP, mana, level, items, visible buffs
- visible minions and monsters, grouped per lane wave or camp
- all structures with HP and vulnerability
- epic objectives: alive or respawn timer
- the team's wards and visible enemy wards
- recent announcements and team pings since the last decision

Vision is shared by the whole team, as in the genre.
What stays private to each seat is intent: allies' standing orders, notes, and plans are never shown, so they travel only through chat and pings.
The engine computes visibility once per team per tick; per-seat filtering happens in the observation filter.
If the chat ablation in section 10 fails, the levers, in order, are: per-seat attention limits (full detail only within the seat's own sight radius, the rest of team vision coarse), then more role-private information.
Both are changes to the observation filter, not to the engine.
Scripted bots receive exactly the observation a model in the same seat would.

### 7.4 Rewards

Sparse: +1 for a win, -1 for a loss, 0 for a draw, at the end.
The step info also exposes per-team components (gold, experience, kills, structures, epic objectives) so RL users can build shaped rewards; moba-env does not choose a shaping.

## 8. Language-model harness

- The simulation pauses while agents decide.
  All ten seats decide at the same tick, every `decision_interval` game seconds (default 4.0, configurable); model calls run concurrently.
- Each seat runs with the same scaffold:
  - A system prompt with the rules summary, the seat's role, its champion kit, the landmark list, and the action format.
  - Per decision, a user message with the seat's observation rendered as compact text, plus team chat received since its last decision.
  - A sliding window of the last few decisions, plus a persistent notes field the agent can rewrite each turn (memory without unbounded context).
- Output is plain-text JSON matching a schema given in the system prompt: `standing_order`, `actions[]`, optional `chat` (at most 200 characters, team only), optional `notes`.
  The parser takes the last JSON object in the response.
  No provider tool-calling: support for forced tool calls varies by model, provider, and self-hosted parser, and plain JSON gives every model the identical scaffold on every endpoint.
  Malformed output keeps the previous standing order and counts as an invalid decision.
- Model settings (reasoning mode, temperature, output token cap) are per seat in the match config.
  The default per-call timeout is 120 seconds of wall-clock time.
  Because the game is paused, response time never affects play, only how long a match takes; latency is recorded per call.
  The rules for which settings are allowed on the published leaderboard are decided in milestone 3.
- Chat is team-only and delivered at the teammates' next decision.
  It is the only free-form channel; the one-message limit per decision and the character cap stop agents from dumping their whole observation into chat.
- Adapters: one OpenAI-compatible adapter (base URL, model, API key from an environment variable, extra request parameters).
  This covers hosted APIs, OpenRouter, and self-hosted vLLM or SGLang.
  A seat can also be a built-in scripted bot.
- Timeouts and retries per call; a timed-out decision keeps the previous standing order and is counted.
- Match config is a TOML file listing seats, seed, decision interval, and caps.
- Outputs per match, in one directory:
  - `result.json`: winner, end reason, duration, per-seat stats (kills, deaths, assists, minion kills, gold, damage, objectives, invalid decision rate, timeouts, tokens, cost estimate)
  - `replay.jsonl`: header (config, seed, map version), state snapshots every 10 ticks, and every event
  - `transcripts/`: every prompt and response per seat

## 9. Scripted bots

Rust module in `moba-core`, one bot per role, using only its team observation and the order set.
- Laners: farm their lane, retreat at low HP, recall when low or rich, buy from a fixed build, ward their lane bushes, contest epic objectives when the team is grouped nearby.
- Jungler: clear camps on a route, take Ember and Titan when allies are near, gank a lane when an enemy is low or overextended.
- Support: follow the bot laner, ward river bushes, heal and shield.
They are not meant to be strong.
They exist to test full games end to end, to provide a fixed baseline on the leaderboard, and to tune numbers.

## 10. Validation

The environment is only useful as a benchmark if these hold.
They are checked at milestone 2 and again before publishing results.
- Bot-vs-bot games end by core destruction (not the time cap) in most seeds, in roughly 20 to 35 minutes.
- Both sides win about equally over many seeds (map fairness).
- Stronger models beat weaker ones more often than not, across side swaps.
- Ablation: disabling chat lowers win rate against the same opponent by a measurable margin.
  If it does not, the game needs more information spread across roles before results are published.

## 11. Engineering requirements

- Determinism: the same seed and the same order stream produce an identical state hash at every tick.
  No hash-map iteration in game logic; units live in a vector with stable IDs; floats use only `+ - * / sqrt` (no trigonometry or other library math whose results can differ across platforms); no wall-clock access in `moba-core`.
- Randomness: none in v1 game rules.
  The core's seeded RNG only keys the per-team observed-id permutation and jitters the scripted bots' timing.
  Each of those uses its own key, derived one-way from the game seed with SHA-256 and a per-purpose domain string, so one key reveals neither the seed nor another key.
  An exact tie in the rules goes to a stateless hash of the tie key, the tick, the site, the unit the tie is broken for, and the tied units' observable keys (`ties::pick`), so no shared random stream couples one tie to another.
- Performance: see section 3.
- Pathfinding: A* on the navigation grid with path smoothing; recomputed when a standing order changes or its target moves far.
- Tests:
  - Rust unit tests per mechanic (damage, cooldowns, vision and bushes, tower targeting, wave spawning, objective spawning and buffs, gold and experience, death and respawn).
  - An integration test that runs scripted 5v5 games to completion on several seeds and checks they end by core destruction.
  - A determinism test that runs the same seed twice and compares state hashes.
  - Python tests for the environment API and for the harness using a stub model that returns fixed actions.
- CLI: `render-map` and `render-state` write SVG images (map, structures, bushes, camps, landmarks, units) for visual checks; `run` plays a scripted match and prints a summary; `bench` measures ticks per second.

## 12. Milestones

1. **Engine and bots.**
   `moba-core` with the full rules in section 6, scripted bots, the CLI, and the Rust tests.
   Done when scripted 5v5 games run to completion deterministically and the SVG render of the map looks right.
2. **Python and language-model harness.**
   `moba-py`, `MobaEnv`, the harness, the OpenAI-compatible adapter, match outputs, Python tests, and a first real match between two models.
3. **Viewer and leaderboard.**
   A web replay viewer, a series runner with side swaps and ratings, and the first published results.
4. **Later.**
   More champions and a draft, tensor observations and a flat action space for deep RL, event-triggered decisions, item recipes.

## 13. Decided vs left to the builder

Decided by the user:
- Approach A (Rust core, Python bindings and harness).
- The game's strategic structure as described in sections 6.2 to 6.6, with original names, numbers, map, and champions.
- Language-model agents with the simulation paused while they decide; models plugged in through OpenAI-compatible endpoints.
- Private repository `danielk927/moba-env`.

My calls (the user can override):
- Map size, tick rate, all numbers in section 6, the five champion kits, names.
- Mirror match with fixed champions in v1.
- Decision interval default of 4 game seconds.
- Chat limits (one message per decision, 200 characters).
- The order set in section 7.2 and the observation contents in section 7.3.
- 40-minute hard cap and the tiebreak.
- Shared team vision with private intent (section 7.3).
- Plain-text JSON output for every model, per-seat model settings, 120-second default timeout (section 8).

Left to the builder:
- Exact map coordinates, wall shapes, bush shapes, lane waypoints, and camp positions, within section 6.2.
- Per-rank ability numbers, stat growth, item list and prices, experience curve.
- Internal module structure, data layout, and the low-level controller's tactics for each standing order.
- Observation text format for language models, as long as it is compact and identical for every model.
