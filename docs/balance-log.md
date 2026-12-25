# Balance log

Each round lists what missed, what changed, and the result.
Every measurement is `moba stats --games 40` (seeds 1 to 40, bots deciding every 10 ticks) unless stated otherwise.
Targets are spec section 6.13; base champion stats stay at spec section 6.7 throughout.

## Round 0: baseline (balance version 1)

13 of 18 measurements missed.
Games never ended: median length 40.0 min (the time cap) and 0% of games ended by core destruction.
Laner level at 35 min was 16.0, laner gold per minute 240.0, support gold per minute 179.3, and the first item costing 2,500 or more came at 19.9 min.
Level 6 mirror duels took 26.4 s (Gravel), 14.9 s (Thorn), 12.9 s (Vesper), 13.8 s (Quill), and 45.5 s (Mender).
The median time-to-kill of champion kills was 4.3 s, and the gold leader at 15 min lost 55% of games.
Blue win rate (52.5%), laner level at 6 and 16 min (6.0 and 10.5), jungle gold per minute (299.8), and the first outer tower (15.9 min) were on target.

## Round 1: bots group under the Titan blessing

Games stalled because of bot behaviour, not numbers: alone in their lanes, evenly matched laners never break a base.
Bots now group in mid lane while their team holds the Titan blessing: laners and the jungler push mid, and the support follows its bot laner there.
A time-based fallback (grouping from 25 or 30 min without the blessing) made games longer, not shorter, because five defenders at their own towers hold off five attackers, so it was dropped.
Bots go home below 40% to 55% of max HP (was 25% to 40%) and join objectives from 65% (was 50%), so fights end in retreats rather than in quick finishes of champions who stayed too long.
Every build now buys one cheap starter (Vitality Gem) and then its first big item, which brings that item into the 9 to 13 minute window.

## Round 2: first-pass numbers

Derived on paper, then refined with scratch sweeps over 40 games each.
Gold per minute: passive income 2.75 per second and minion gold 26 / 18 / 75 / 75 add about 45 gold per minute for everyone and about 30 more for laners.
Experience: 340 to reach level 2 plus 60 per further level makes 6, 11, and 17 the levels at about 6, 16, and 30 minutes of laning experience.
Time-to-kill: kills in games come from ganks, finishes, and teamfights, so their median is roughly half a fresh 1v1 duel.
To keep it above 6 s while level 6 duels stay under 12 s, durability grows faster than damage: HP growth doubled, armor and MR growth doubled, and defensive item stats (HP, armor, MR) four times as large.
Ability damage carries the duel instead of scaling ratios: AD and AP ratios are 0.3 of their old values, rank 4 and 5 increments are 0.3 of theirs, and ultimates start at half damage and grow more slowly.
Each champion's ability damage was then scaled so its level 6 mirror duel takes about 11 s.
Gravel's Stone Skin is halved and its armor growth is half its old value, since its spec armor already makes it the tankiest.
Mender needed more than damage: Mend heals a quarter as much, Sanctuary 0.3 as much, Bind recharges in 0.6 of the time, AD growth is 10, attack speed growth 0.03, and HP growth stays at 80.
Kill gold is 500 (was 300) so a lead at 15 minutes decides more games.
Structures: towers 2,750 HP, core towers and barracks 2,000, the core 3,200, so pushes under the blessing end the game.
Result: 1 miss, the gold leader at 15 min losing 42.5% of games (target 15% to 35%).
Game length 32.4 min with 97.5% of games ending by core destruction, duels 9.9 to 11.4 s, kill time-to-kill 7.0 s, and the first outer tower at 12.9 min.

## Round 3: `moba tune` (balance version 2)

`moba tune --games-per-eval 40 --iters 1` started from round 2 at objective 0.375, the gold-leader miss alone.
It moved caster minion gold from 18 to 16 (objective 0.250), super minion gold from 75 to 80 (0.125), and passive income from 2.75 to 3.0 per second (0.000), and was stopped there since no move can beat zero.
Result: every target met.
Game length 31.4 min with 100% of games ending by core destruction, Blue winning 40.0%, laner levels 6.0 / 12.0 / 17.0, gold per minute 327.0 / 325.5 / 262.3 (laner, jungle, support), and the first big item at 11.1 min.
Duels take 9.9 to 11.4 s, kills take 7.4 s, the first outer tower falls at 13.4 min, and the gold leader at 15 min loses 27.5% of games.
Blue win rate, laner level at 16 min, and laner level at 35 min sit on the edges of their ranges.
On seeds 41 to 80 the same balance misses two targets, Blue winning 62.5% and the gold leader losing 47.5%; over seeds 1 to 80 together Blue wins 51.2% and the gold leader loses 37.5%.
The gold-leader target is therefore met on the measured seeds but not with margin.
Raising kill gold to 650 or tower gold to 300 did not lower it over 80 seeds (40.0% and 45.0%), so a lead in gold is not what decides these games; Titan fights are.
The balance version is now 2.

## Round 4: leads turn into Titan (balance version 3)

From here acceptance is every target over seeds 1 to 80, with seeds 81 to 120 as a held-out check.
Version 2 met every target on seeds 1 to 40 but, over seeds 1 to 80, the gold leader at 15 min lost 37.5% of games.
Measured before changing anything, over seeds 1 to 80 on version 2:
- Kills per game averaged 4.4, 2.0 of them by 15 min.
- The 15-min gold difference had a median of 1,324 (10th to 90th percentile 286 to 2,887), and the 15-min leader still led in 67 of 80 games at 20 min.
- The team that killed Titan first won 77 of 80 games, but it was the 15-min leader in only 49.
- At the first Titan kill the other team had 0.5 champions within 1,500 of the pit on average, any at all in only 16 games, and almost no deaths near the pit in the 40 s before it.
So leads were neither small nor fleeting: Titan was an uncontested race, won by whichever jungler reached level 11 and gathered four allies first.
Things that did not help:
- Bots staying in fights they were winning below their go-home threshold gave 4.6 kills per game, and the leader still lost 40.0% to 45.0%.
- Calling Titan as soon as it spawns gave 41.2%.
- Calling allies to Titan on seeing enemies there gave 40.0% to 41.2%.
- Bots going home at 25% to 40% gave 7.2 kills per game and 32.5%, but kills then took 5.8 s, below the 6 s target.
What fixed it: a jungler whose team leads on the public score (kills plus structures destroyed) calls Titan as soon as it is up, while a team behind waits for its jungler's level.
With that, the gold leader at the moment of the first Titan kill took it in 78 of 80 games, and the 15-min leader lost 28.8%.
Games then ended at 25.1 min and laners finished at level 15, so structures and experience moved:
- Towers have 3,000 HP; core towers and barracks have 3,750, and the core 6,000.
- Experience is 420 to reach level 2 plus 40 per further level.
- Defensive item stats are 1.25 times their round 3 values, which keeps kill time-to-kill above 6 s.
Result over seeds 1 to 80: every target met, with the gold leader losing 23.8% of games.
Over seeds 1 to 120, kills per game average 3.2 (1.2 by 15 min) and the gold leader loses 27.5%.
Held out, on seeds 81 to 120, Blue wins 35.0% of games, outside its 40% to 60% range.
That comes from a side asymmetry older than this round: Blue loses the first bot outer tower more often than Red.
On version 1 the first tower lost was Blue's bot outer in 46 of 120 games and Red's in 32; on version 3 the counts are 84 and 35.
Counting structures in the score turns that asymmetry into Titan calls: Red wins 73 of 120 games.
Counting only kills gives Blue 51.7% over 120 games, but the gold leader then loses 38.3%.
The map is mirror-symmetric cell by cell, and minion waves without champions stay even, so the asymmetry comes from champions, bots or the controller; it is not yet found.

## The side asymmetry, found (balance version 3, no number changed)

Two causes, neither of them a balance number, explain the Red-side asymmetry above.
- Most bush centres sit on a cell corner or edge, so several cells were equally near, and the bots' ward spots kept the first in scan order.
  Mirror seats got spots that were not mirror images for 16 of 22 bushes.
  Blue's support river spot sat behind a wall, and the way round it first leads out of the support's ward-trip radius, so its order flipped between walking to the bush and following its bot laner every decision.
  Blue's bot laner fought alone for long stretches.
- Every grid cell held its bottom edge, which `mirror` turns into a top edge, so a point on a cell edge or corner and its mirror image fell in cells that were not mirror images.
  Every authored map point is such a point, so Red's paths from fountains, camps and lane waypoints were up to 36 units shorter than Blue's, and sight lines from them could differ.
  `nearest_walkable` broke distance ties in scan order the same way.
Ward spots now break ties toward the team's fountain, a ward trip needs the bush in straight sight, cells hold their left and top edges, and `nearest_walkable` breaks ties with keys `mirror` keeps.
Over seeds 1 to 120, Red now wins 63 games (73 before), and the first tower lost is Blue's bot outer in 66 and Red's in 51 (84 and 35 before).
Over seeds 1 to 400, Blue wins 197 and Red 203 (175 and 225 before), and seeds 401 to 800 give 210 and 190.
Over seeds 1 to 80, every target is met, with Blue winning 50.0% and the gold leader losing 35.0%; over seeds 1 to 400 every target is met too, with the gold leader losing 31.0%.
Held out, on seeds 81 to 120, Blue wins 42.5%, but the median time-to-kill of champion kills is 5.6 s, under its 6 s floor; it is 7.2 s over seeds 1 to 80 and 6.5 s over seeds 1 to 400.

## Round 5: fair tie-breaks slow the first tower (balance version 4)

The final review's fix wave stopped every target choice from breaking exact ties by internal unit id.
Minions, towers, the controller's nearest-target and last-hit choices, the bots' ward spots, and the jungler's camp casts now break them by what the choosing team sees, mirrored for Red.
Measured over seeds 1 to 80 on version 3 after those fixes, one target missed: the first outer tower fell at a median of 16.2 min, over its 16 min ceiling.
Blue won 45.0% of games and the gold leader at 15 min lost 30.0%.
Reverting one tie-break at a time located the cause: with minion targeting back on unit ids the first tower fell at 15.5 min again, while reverting the tower or the controller tie-break left it at 16.2 min.
Minions in a wave walk in step, so exact distance ties among their targets are common, and the fair key changes which enemy minion each wave focuses first.
What changed: towers deal 40% of a melee or caster minion's max HP per shot (45% before); siege and super minions are unchanged.
Lowering every tower's HP from 3,000 to 2,800 also met every target (first tower 15.6 min), but it changes every siege, champions' included, while the minion-damage fraction only changes how long waves last under towers, the part of the game the minion tie-break moved.
Result over seeds 1 to 80: every target met, with the first outer tower at 15.1 min, game length 30.1 min, Blue winning 42.5%, and the gold leader losing 26.2%.
Held out, on seeds 81 to 120, every target is met too, with Blue winning 45.0%, kills taking 6.5 s, and the gold leader losing 20.0%.
Over seeds 1 to 400 every target is met, with Blue winning 46.2%, kills taking 6.9 s, the first outer tower at 15.5 min, and the gold leader losing 28.0%.
The balance version is now 4.

## Round 6: per-purpose seeds, and a 400-seed gate (balance version 5)

Milestone 2 derives a separate key from the game seed for observed ids, for ties, and for each bot (`rng::derive_seed`), and salts each tie with the unit it is broken for.
No rule changed, but every bot game now draws different random numbers.
On version 4 after that change, seeds 1 to 80 missed one target: the first outer tower fell at a median of 16.04 min, over its 16 min ceiling.
That miss was sampling, not behavior.
Over seeds 1 to 400 the first-tower median is 15.5 min with the old seeding, with derived seeds alone, and with tie salts too (15.52, 15.50, and 15.50 min).
Version 4 with the new seeding meets every target over seeds 1 to 400, with Blue winning 49.2%, kills taking 7.1 s, and the gold leader losing 31.8%.
Medians and shares over 80 seeds scatter around their 400-seed values.
On version 4 with the old seeding, the five blocks of 80 seeds in 1 to 400 put the first tower at 15.1, 15.9, 15.5, 16.0, and 16.4 min, so seeds 1 to 80 had met the target by the luck of the draw.
With the new seeding, the blocks' Blue win rates run from 38.8% to 57.5%, and the gold leader loses from 27.5% to 38.8%.
So the pacing gate (`bot_games_hit_targets`) now plays seeds 1 to 400, and seeds 401 to 480 are held out.
The first-tower median still sat only half a minute under its ceiling, ahead of the behavior changes milestone 2 makes next, so this round buys it margin.
The first outer tower is a bot lane tower in 389 of 400 games, and it falls a median of 2.75 min after the first Ember kill (itself at a median of 12.7 min), when the bot lane pushes.
Lowering towers' minion damage further, to 37.5% or 35% of a minion's max HP, leaves the 400-seed median at 15.5 min, so round 5's change from 45% to 40% likely met the target on seeds 1 to 80 by the same luck.
Tower HP moves it: 2,900 HP gives 15.4 min over seeds 1 to 400, and 2,800, 2,750, 2,700, and 2,600 HP give 15.1, 15.0, 15.0, and 15.0 min, with every block of 80 seeds at 15.5 min or under.
2,700 HP was chosen while the gate still played seeds 1 to 80, as the smallest cut tried that met every target there.
At 2,800 and 2,750 HP, seeds 1 to 80 missed the Blue win rate (37.5% and 38.8%), which over seeds 1 to 400 is 48.2% and 51.2%.
Over seeds 1 to 400, every cut tried from 2,800 HP down meets every target.
What changed: towers have 2,700 HP (3,000 before); core towers, barracks, and the core are unchanged.
Result over seeds 1 to 400: every target met, with the first outer tower at 15.0 min, game length 29.2 min, Blue winning 50.0%, kills taking 7.2 s, and the gold leader losing 31.5%.
Held out, on seeds 401 to 480, every target is met too, with the first outer tower at 14.8 min, Blue winning 58.8%, kills taking 7.0 s, and the gold leader losing 26.2%.
Four of the five blocks of 80 seeds in 1 to 400 meet every target; in seeds 321 to 400 the gold leader loses 37.5%.
Seeds 1 to 80 and 81 to 120 meet every target, with Blue winning 41.2% and 40.0%.
The balance version is now 5.

## Round 7 — Core access and equipment paths (balance version 6)

The enemy spawn point could leave a wave outside acquisition range of an exposed core.
Every lane now ends at the core, while spawn positions and the two defending tower requirements stay the same.
A regression test sends unopposed waves from all three lanes for both teams and checks actual core damage.

The shop now credits owned components when buying an upgrade.
The first 400 games missed one target, with the team leading at 15 minutes losing 36.5% of games.
The scripted buyers kept repurchasing starter parts consumed by completed upgrades.
They now skip those parts and pay the same remaining prices as players.
The targets stayed fixed.

| Scripted bots, decisions every 10 ticks | Seeds 1–400 | Held out 401–480 |
| --- | ---: | ---: |
| Targets met | 18/18 | 18/18 |
| Median length | 26.2 min | 25.8 min |
| Games ending by core destruction | 99.2% | 100% |
| Blue wins | 51.8% | 48.8% |
| First item worth at least 2,500 gold | 11.9 min | 11.9 min |
| First outer tower destroyed | 15.0 min | 14.6 min |
| Median champion kill time | 6.2 s | 6.1 s |
| Gold leader at 15 minutes loses | 34.0% | 32.5% |

These games use the scripted controller. The player arena separately exercises cast times,
screen controls and the LaneBot purchasing strategy. Its matches are excluded from this table.

## Lane spacing under rules 3, balance version 6

Formation and separation change where units acquire targets, how long they live and which structures they pressure. The deterministic seed 1 hash now includes wave and file identity and the cast origin on active effects. The new rules leave damage, windups and balance parameters unchanged.

| Scripted bots, decisions every ten ticks | Seeds 1–400 | Held out 401–480 |
| --- | ---: | ---: |
| Median length | 28.2 min | 28.1 min |
| Core destruction | 98.5% | 96.2% |
| Blue wins | 43.5% | 50.0% |
| First outer tower destroyed | 14.9 min | 15.4 min |
| Gold leader at 15 minutes loses | 27.5% | 40.0% |

All 18 acceptance targets passed on 400 games. The held-out comeback rate exceeded the 35% ceiling. Keep this miss visible. No target, bot or balance value was adjusted on those seeds.


## Arena player recordings v4

In player matches only, the melee, caster, siege and super attack rates change from 1.25, 0.67, 0.67 and 0.85 to 0.90, 0.50, 0.50 and 0.67 per second. Minion projectile speed changes from 2,000 to 1,250 ground units per second. This gives a player more time to read a windup or a shot. The change reduces sustained minion damage. Per-hit damage, wave schedule, minion movement and all champion, spell, monster and structure parameters stay fixed. The strategic stats harness retains balance v6.

On seed 1 in the blue Vesper mid-lane drill with the stock screen bot, two allied casters released at tick 1248, hit at 1255 and released again at 1288. The first six melee units traded at 1249 and 1271. In ten waves the bot secured 27 of 53, compared with 17 of 53 on player v3. This single run measures a changed opportunity set and cannot predict human performance.
