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
