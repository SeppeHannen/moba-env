//! Match metrics from bot games, their summary against the pacing targets (spec
//! section 6.13), and the mirror duel sandbox.
//!
//! These are engine-internal measuring tools: unlike agents, they read `Game` directly.

use crate::abilities::{self, Targeting};
use crate::balance::Balance;
use crate::bots::run_bot_match_with;
use crate::champions::{ChampionKind, default_level_order};
use crate::economy::{self, MAX_LEVEL};
use crate::events::Event;
use crate::game::{EndReason, Game, GameConfig};
use crate::map::{MAP_SIZE, StructureKind, TowerTier};
use crate::math::Vec2;
use crate::orders::{Action, CastTarget, Command, StandingOrder};
use crate::types::{Role, Seat, Slot, TICKS_PER_SEC, Team, Tick, secs};
use crate::vision;
use std::cmp::Ordering;
use std::sync::Arc;

/// Game minutes at which `MatchMetrics::level_at` samples levels.
const LEVEL_MINUTES: [f32; 3] = [6.0, 16.0, 35.0];
/// Game minute at which `MatchMetrics::gold_leader_at_15` compares the teams.
const GOLD_LEAD_MINUTE: f32 = 15.0;
/// The cheapest item `MatchMetrics::first_big_item_secs` counts.
const BIG_ITEM_COST: f32 = 2500.0;
/// More than this long without enemy-champion damage ends an engagement.
const ENGAGEMENT_GAP_SECS: f32 = 3.0;
/// The fewest games the side-balance target holds over (spec section 6.13).
const SIDE_BALANCE_GAMES: usize = 40;
/// The level of the mirror duels (spec section 6.13).
const DUEL_LEVEL: u8 = 6;
/// How far apart the duellists start, centre to centre.
const DUEL_DISTANCE: f32 = 400.0;
/// A duel with no death by then reports this many seconds.
const DUEL_CAP_SECS: f32 = 60.0;
/// The roles `MetricsSummary` counts as laners.
const LANERS: [Role; 3] = [Role::Top, Role::Mid, Role::Bot];

/// What one bot match measured. Times are game seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchMetrics {
    pub seed: u64,
    pub balance_version: u32,
    pub winner: Option<Team>,
    pub reason: EndReason,
    pub duration_secs: f32,
    /// Gold earned (starting gold excluded) per game minute, indexed by seat.
    pub gpm: [f32; 10],
    /// Indexed by seat: the level at 6, 16, and 35 minutes, `None` at a minute the
    /// game did not reach.
    pub level_at: [[Option<u8>; 3]; 10],
    /// Indexed by seat: when the champion first held an item costing at least 2,500.
    pub first_big_item_secs: [Option<f32>; 10],
    /// For each champion kill (a death credited to an enemy champion), seconds from
    /// the start of the victim's engagement (its first enemy-champion damage since it
    /// last respawned or after more than 3 s without any) to its death.
    pub kill_ttk_secs: Vec<f32>,
    pub first_outer_tower_secs: Option<f32>,
    /// The team with more gold earned at 15 minutes; `None` on a tie or when the game
    /// ended earlier.
    pub gold_leader_at_15: Option<Team>,
}

/// The metrics of many matches, one field per row of spec section 6.13. Medians and
/// shares are `None` when nothing was measured.
#[derive(Clone, Debug, PartialEq)]
pub struct MetricsSummary {
    pub games: usize,
    /// Median game length, in minutes.
    pub game_length_mins: Option<f32>,
    /// Share of games that ended with a core destroyed, in percent.
    pub core_destroyed_pct: Option<f32>,
    /// Share of the games with a winner that Blue won, in percent.
    pub blue_win_pct: Option<f32>,
    /// Median level of the laners (top, mid, and bot) at 6, 16, and 35 minutes, over
    /// the games that reached each.
    pub laner_level: [Option<f32>; 3],
    /// Median gold per minute of laners, junglers, and supports.
    pub gpm: [Option<f32>; 3],
    /// Median over every champion of the minute it first held an item costing at least
    /// 2,500; a champion that never did counts as later than all that did.
    pub first_big_item_mins: Option<f32>,
    /// Each champion's level 6 mirror duel time-to-kill, in seconds. `summarize`
    /// leaves it empty; callers fill it in with `duels`.
    pub duel_ttk_secs: Vec<(ChampionKind, f32)>,
    /// Median time-to-kill over every champion kill, in seconds.
    pub kill_ttk_secs: Option<f32>,
    /// Median minute the first outer tower fell; a game in which none fell counts as
    /// later than all others.
    pub first_outer_tower_mins: Option<f32>,
    /// Share of the games with a gold leader at 15 minutes and a winner that the
    /// leader lost, in percent.
    pub gold_leader_loses_pct: Option<f32>,
}

/// What a row of `TARGETS` measures: one variant per row, in row order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    GameLength,
    CoreDestroyed,
    BlueWinRate,
    LanerLevelAt6,
    LanerLevelAt16,
    LanerLevelAt35,
    LanerGpm,
    JungleGpm,
    SupportGpm,
    FirstBigItem,
    MirrorDuel,
    KillTtk,
    FirstOuterTower,
    GoldLeaderLoses,
}

impl Metric {
    /// This metric's row of `TARGETS`.
    pub fn target(self) -> &'static Target {
        const ROWS: &[Target] = &TARGETS;
        ROWS.iter()
            .find(|t| t.metric == self)
            .expect("TARGETS has a row for every metric")
    }
}

/// The acceptable range of one metric.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    /// Which value of a `MetricsSummary` it holds (see `measurements`).
    pub metric: Metric,
    /// Its printed name.
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    /// Printed after values, including any leading space.
    pub unit: &'static str,
}

/// The pacing targets of spec section 6.13, in its row order. "About 6 / 11 / 18
/// (median within 1)" is a range of 1 either side.
#[rustfmt::skip]
pub const TARGETS: [Target; 14] = {
    use Metric::*;
    [
        target(GameLength, "game length (median)", 25.0, 35.0, " min"),
        target(CoreDestroyed, "games ending by core destruction", 80.0, 100.0, "%"),
        target(BlueWinRate, "Blue win rate", 40.0, 60.0, "%"),
        target(LanerLevelAt6, "laner level at 6 min (median)", 5.0, 7.0, ""),
        target(LanerLevelAt16, "laner level at 16 min (median)", 10.0, 12.0, ""),
        target(LanerLevelAt35, "laner level at 35 min (median)", 17.0, 19.0, ""),
        target(LanerGpm, "laner gold per minute (median)", 300.0, 400.0, ""),
        target(JungleGpm, "jungle gold per minute (median)", 280.0, 360.0, ""),
        target(SupportGpm, "support gold per minute (median)", 200.0, 280.0, ""),
        target(FirstBigItem, "first item costing 2,500 or more (median)", 9.0, 13.0, " min"),
        target(MirrorDuel, "mirror duel time-to-kill at level 6", 6.0, 12.0, " s"),
        target(KillTtk, "time-to-kill of champion kills (median)", 6.0, 15.0, " s"),
        target(FirstOuterTower, "first outer tower destroyed (median)", 10.0, 16.0, " min"),
        target(GoldLeaderLoses, "gold leader at 15 min loses", 15.0, 35.0, "%"),
    ]
};

const fn target(
    metric: Metric,
    label: &'static str,
    min: f32,
    max: f32,
    unit: &'static str,
) -> Target {
    Target {
        metric,
        label,
        min,
        max,
        unit,
    }
}

impl Target {
    /// `value` with the unit, or "n/a" without one.
    pub fn show(&self, value: Option<f32>) -> String {
        value.map_or_else(|| "n/a".to_string(), |v| format!("{v:.1}{}", self.unit))
    }

    /// The range, as in "25 to 35 min".
    pub fn range(&self) -> String {
        format!("{} to {}{}", self.min, self.max, self.unit)
    }
}

/// One summary value held to its target.
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    /// The target's label, naming the champion for a duel.
    pub label: String,
    pub value: Option<f32>,
    pub target: Target,
}

impl Measurement {
    /// How far the value lies outside the target range, in range widths: zero inside
    /// it (edges included), `None` without a value.
    pub fn miss(&self) -> Option<f32> {
        let (t, v) = (&self.target, self.value?);
        Some((t.min - v).max(v - t.max).max(0.0) / (t.max - t.min))
    }
}

/// Every value of `s` with its target, in `TARGETS` order, with one duel entry per
/// champion in `s.duel_ttk_secs` (none when it is empty). Each row's value is picked
/// by its `metric`, so the order of `TARGETS` decides only the order of the result. The
/// Blue win rate of fewer than 40 games has no value, its label giving the count.
pub fn measurements(s: &MetricsSummary) -> Vec<Measurement> {
    let mut all = Vec::new();
    for target in TARGETS {
        let value = match target.metric {
            Metric::GameLength => s.game_length_mins,
            Metric::CoreDestroyed => s.core_destroyed_pct,
            Metric::BlueWinRate if s.games < SIDE_BALANCE_GAMES => {
                all.push(Measurement {
                    label: format!(
                        "{} ({} games, {SIDE_BALANCE_GAMES} or more needed)",
                        target.label, s.games
                    ),
                    value: None,
                    target,
                });
                continue;
            }
            Metric::BlueWinRate => s.blue_win_pct,
            Metric::LanerLevelAt6 => s.laner_level[0],
            Metric::LanerLevelAt16 => s.laner_level[1],
            Metric::LanerLevelAt35 => s.laner_level[2],
            Metric::LanerGpm => s.gpm[0],
            Metric::JungleGpm => s.gpm[1],
            Metric::SupportGpm => s.gpm[2],
            Metric::FirstBigItem => s.first_big_item_mins,
            Metric::MirrorDuel => {
                all.extend(s.duel_ttk_secs.iter().map(|&(champ, secs)| Measurement {
                    label: format!("{} ({champ:?})", target.label),
                    value: Some(secs),
                    target,
                }));
                continue;
            }
            Metric::KillTtk => s.kill_ttk_secs,
            Metric::FirstOuterTower => s.first_outer_tower_mins,
            Metric::GoldLeaderLoses => s.gold_leader_loses_pct,
        };
        all.push(Measurement {
            label: target.label.to_string(),
            value,
            target,
        });
    }
    all
}

/// One line per target `s` misses (a value outside its range, or no value), naming
/// the metric, the value, and the target; empty when every target is met.
pub fn target_misses(s: &MetricsSummary) -> Vec<String> {
    measurements(s)
        .into_iter()
        .filter(|m| m.miss() != Some(0.0))
        .map(|m| {
            let t = m.target;
            format!("{}: {}, target {}", m.label, t.show(m.value), t.range())
        })
        .collect()
}

/// Plays a bot match (see `run_bot_match_with`) and measures it.
pub fn collect_metrics(config: GameConfig, decide_every_ticks: u32) -> MatchMetrics {
    let (seed, balance_version) = (config.seed, config.balance.version);
    let mut tracker = Tracker::default();
    let game = run_bot_match_with(config, decide_every_ticks, &mut |g| tracker.observe(g));
    let outcome = game.outcome.expect("bot matches play to an outcome");
    let duration_secs = outcome.tick as f32 / TICKS_PER_SEC as f32;
    MatchMetrics {
        seed,
        balance_version,
        winner: outcome.winner,
        reason: outcome.reason,
        duration_secs,
        gpm: Seat::ALL.map(|s| game.champion_state(s).log.gold_earned / (duration_secs / 60.0)),
        level_at: tracker.level_at,
        first_big_item_secs: tracker.first_big_item_secs,
        kill_ttk_secs: tracker.kill_ttk_secs,
        first_outer_tower_secs: tracker.first_outer_tower_secs,
        gold_leader_at_15: tracker.gold_leader_at_15,
    }
}

/// Summarizes `runs`. Only medians of sorted values and shares of counts are taken,
/// so the order of `runs` makes no difference.
pub fn summarize(runs: &[MatchMetrics]) -> MetricsSummary {
    // Percent of the runs `counted` picks for which `hit` holds.
    let share = |hit: &dyn Fn(&MatchMetrics) -> bool, counted: &dyn Fn(&MatchMetrics) -> bool| {
        let n = runs.iter().filter(|m| counted(m)).count();
        let hits = runs.iter().filter(|m| counted(m) && hit(m)).count();
        (n > 0).then(|| 100.0 * hits as f32 / n as f32)
    };
    let level = |k: usize| {
        let reached = seat_values(runs, &LANERS, |m, i| m.level_at[i][k]);
        median(reached.into_iter().flatten().map(f32::from).collect())
    };
    let gpm = |roles: &[Role]| median(seat_values(runs, roles, |m, i| m.gpm[i]));
    let mins = |secs: Option<f32>| secs.map(|s| s / 60.0);
    MetricsSummary {
        games: runs.len(),
        game_length_mins: median(runs.iter().map(|m| m.duration_secs / 60.0).collect()),
        core_destroyed_pct: share(&|m| m.reason == EndReason::CoreDestroyed, &|_| true),
        blue_win_pct: share(&|m| m.winner == Some(Team::Blue), &|m| m.winner.is_some()),
        laner_level: [level(0), level(1), level(2)],
        gpm: [gpm(&LANERS), gpm(&[Role::Jungle]), gpm(&[Role::Support])],
        first_big_item_mins: median_time(seat_values(runs, &Role::ALL, |m, i| {
            mins(m.first_big_item_secs[i])
        })),
        duel_ttk_secs: Vec::new(),
        kill_ttk_secs: median(runs.iter().flat_map(|m| m.kill_ttk_secs.clone()).collect()),
        first_outer_tower_mins: median_time(
            runs.iter()
                .map(|m| mins(m.first_outer_tower_secs))
                .collect(),
        ),
        gold_leader_loses_pct: share(&|m| m.gold_leader_at_15 != m.winner, &|m| {
            m.gold_leader_at_15.is_some() && m.winner.is_some()
        }),
    }
}

/// `f(run, seat index)` for every seat of `roles` in every run.
fn seat_values<T>(
    runs: &[MatchMetrics],
    roles: &[Role],
    f: impl Fn(&MatchMetrics, usize) -> T,
) -> Vec<T> {
    let seats: Vec<usize> = Seat::ALL
        .into_iter()
        .filter(|s| roles.contains(&s.role()))
        .map(|s| s.0 as usize)
        .collect();
    let f = &f;
    runs.iter()
        .flat_map(|m| seats.iter().map(move |&i| f(m, i)))
        .collect()
}

/// The median (the mean of the middle two for an even count); `None` when empty.
fn median(values: Vec<f32>) -> Option<f32> {
    median_time(values.into_iter().map(Some).collect())
}

/// The median of the times something happened, where `None` (it never did) counts as
/// later than every time; `None` when empty or when the median falls on a never.
fn median_time(mut times: Vec<Option<f32>>) -> Option<f32> {
    times.sort_by(|a, b| match (a, b) {
        (Some(a), Some(b)) => a.total_cmp(b),
        _ => a.is_none().cmp(&b.is_none()),
    });
    let n = times.len();
    if n == 0 {
        return None;
    }
    Some((times[(n - 1) / 2]? + times[n / 2]?) / 2.0)
}

/// Each champion's level 6 mirror duel time-to-kill under `balance` (see `run_duel`),
/// in `ChampionKind::ALL` order.
pub fn duels(balance: &Balance) -> Vec<(ChampionKind, f32)> {
    ChampionKind::ALL
        .into_iter()
        .map(|c| (c, run_duel(balance, c, DUEL_LEVEL)))
        .collect()
}

/// Seconds until the first death when two copies of `champ` at `level` (no items,
/// skill points spent by `default_level_order`) start 400 apart on open ground (the
/// mid lane at the map's centre, as mirror images) in a sandbox game, each with
/// `AttackUnit` on the other casting every learned ability it can aim at an enemy,
/// and casting each learned ability that may target the caster (Mend) on itself
/// whenever it is hurt. Abilities that target another ally only (Bulwark) have no
/// one to cast on. A duel with no death in 60 s reports 60.
pub fn run_duel(balance: &Balance, champ: ChampionKind, level: u8) -> f32 {
    duel(balance, champ, level).0
}

/// `run_duel`, with the game as the duel left it.
fn duel(balance: &Balance, champ: ChampionKind, level: u8) -> (f32, Game) {
    let config = GameConfig {
        balance: Arc::new(balance.clone()),
        ..GameConfig::sandbox(0)
    };
    let mut g = Game::new(config);
    let role = Role::ALL
        .into_iter()
        .find(|&r| ChampionKind::for_role(r) == champ)
        .expect("every champion has a role");
    let seats = Team::ALL.map(|t| Seat::of(t, role));
    let level = level.clamp(1, MAX_LEVEL);
    for (seat, spot) in seats.into_iter().zip(duel_spots()) {
        // One level at a time, so that no rounding can stop short of `level`.
        while g.champion_state(seat).level < level {
            let next = economy::xp_to_next(&balance.economy, g.champion_state(seat).level);
            economy::grant_xp(&mut g, seat, next);
        }
        for &slot in &default_level_order(champ)[..usize::from(level)] {
            abilities::level_up(&mut g, seat, slot).expect("the default level order is legal");
        }
        let id = g.champion_id(seat);
        g.unit_mut(id).expect("champions are never removed").pos = spot;
    }
    vision::vision_phase(&mut g);
    let defs = &balance.champion(champ).abilities;
    for (seat, foe) in seats.into_iter().zip([seats[1], seats[0]]) {
        let ranks = g.champion_state(seat).ranks;
        let cast = [Slot::Q, Slot::W, Slot::E, Slot::R]
            .into_iter()
            .filter(|s| ranks[s.index()] > 0)
            .filter(|s| {
                !matches!(
                    defs[s.index()].targeting,
                    Targeting::AllyChampion | Targeting::OtherAllyChampion
                )
            })
            .collect();
        let target = g.champion_id(foe);
        g.issue(
            seat,
            Command::Order(StandingOrder::AttackUnit { target, cast }),
        )
        .expect("each duellist sees the other");
    }
    // Ally-targeted abilities cannot be in a cast list; those that may target the
    // caster (Mend) are cast on itself whenever it is hurt and they are ready.
    let ranks = g.champion_state(seats[0]).ranks;
    let self_casts: Vec<Slot> = [Slot::Q, Slot::W, Slot::E, Slot::R]
        .into_iter()
        .filter(|s| ranks[s.index()] > 0 && defs[s.index()].targeting == Targeting::AllyChampion)
        .collect();
    for ticks in 1..=secs(DUEL_CAP_SECS) {
        for seat in seats {
            let me = g.champion(seat);
            if me.hp < me.stats.max_hp {
                let target = CastTarget::Unit(me.id);
                for &slot in &self_casts {
                    // Refused at no cost while on cooldown or short of mana.
                    let _ = g.issue(seat, Command::Act(Action::Cast { slot, target }));
                }
            }
        }
        g.tick();
        if seats.iter().any(|&s| !g.champion(s).alive) {
            return (ticks as f32 / TICKS_PER_SEC as f32, g);
        }
    }
    (DUEL_CAP_SECS, g)
}

/// Where the Blue and the Red duellist start: `DUEL_DISTANCE` apart on the mid lane,
/// mirror images of each other across the map's centre.
fn duel_spots() -> [Vec2; 2] {
    let centre = Vec2::new(MAP_SIZE / 2.0, MAP_SIZE / 2.0);
    let offset = Vec2::new(1.0, 1.0) * (DUEL_DISTANCE / 2.0 / 2.0f32.sqrt());
    [centre - offset, centre + offset]
}

/// What `collect_metrics` notes as a match plays, looking at it after every tick.
#[derive(Default)]
struct Tracker {
    /// How many of `Game::events` have been looked at.
    events_seen: usize,
    /// Indexed by seat, then like `LEVEL_MINUTES`.
    level_at: [[Option<u8>; 3]; 10],
    first_big_item_secs: [Option<f32>; 10],
    gold_leader_at_15: Option<Team>,
    /// Indexed by seat: the last tick an enemy champion damaged it.
    last_hit: [Option<Tick>; 10],
    /// Indexed by seat: the tick its engagement began, while one is under way. A
    /// death ends it.
    engaged_since: [Option<Tick>; 10],
    kill_ttk_secs: Vec<f32>,
    first_outer_tower_secs: Option<f32>,
}

impl Tracker {
    /// Looks at `g` just after one of its ticks.
    fn observe(&mut self, g: &Game) {
        let now = g.tick;
        for (k, minute) in LEVEL_MINUTES.into_iter().enumerate() {
            if now == secs(minute * 60.0) {
                for s in Seat::ALL {
                    self.level_at[s.0 as usize][k] = Some(g.champion_state(s).level);
                }
            }
        }
        if now == secs(GOLD_LEAD_MINUTE * 60.0) {
            let [blue, red] = &g.teams;
            self.gold_leader_at_15 = match blue.gold_earned.total_cmp(&red.gold_earned) {
                Ordering::Greater => Some(Team::Blue),
                Ordering::Less => Some(Team::Red),
                Ordering::Equal => None,
            };
        }
        let balance = g.balance();
        for s in Seat::ALL {
            let items = g.champion_state(s).items;
            let big = (items.iter().flatten()).any(|i| balance.item(i.id).cost >= BIG_ITEM_COST);
            let first = &mut self.first_big_item_secs[s.0 as usize];
            if big && first.is_none() {
                *first = Some(g.game_secs());
            }
        }
        self.note_hits(g);
        for &(tick, ref event) in &g.events[self.events_seen..] {
            match event {
                Event::ChampionKilled { victim, killer, .. } => {
                    let engaged = self.engaged_since[victim.0 as usize].take();
                    if let (Some(_), Some(start)) = (killer, engaged) {
                        let ttk = (tick - start) as f32 / TICKS_PER_SEC as f32;
                        self.kill_ttk_secs.push(ttk);
                    }
                }
                Event::StructureDestroyed {
                    kind:
                        StructureKind::Tower {
                            tier: TowerTier::Outer,
                            ..
                        },
                    ..
                } => {
                    let at = tick as f32 / TICKS_PER_SEC as f32;
                    self.first_outer_tower_secs.get_or_insert(at);
                }
                _ => {}
            }
        }
        self.events_seen = g.events.len();
    }

    /// Notes the enemy-champion damage each champion took in the tick just played,
    /// from its own record of its attackers (which a death leaves until the respawn).
    /// A hit begins an engagement unless one is under way and the last hit came at
    /// most 3 s before.
    fn note_hits(&mut self, g: &Game) {
        let gap = secs(ENGAGEMENT_GAP_SECS);
        for s in Seat::ALL {
            let i = s.0 as usize;
            let by = g.champion_state(s).last_damaged_by;
            let (Some(h), last) = (by.into_iter().max().flatten(), self.last_hit[i]) else {
                continue;
            };
            if last.is_some_and(|l| h <= l) {
                continue;
            }
            if self.engaged_since[i].is_none() || last.is_some_and(|l| h - l > gap) {
                self.engaged_since[i] = Some(h);
            }
            self.last_hit[i] = Some(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat::OnHit;
    use crate::effects::{Area, Zone, ZoneEffect};
    use crate::game::Game;
    use crate::items::{ItemId, ItemSlot};
    use crate::map::{StructureKind, TowerTier};
    use crate::stats::DamageType;
    use crate::testkit::{hp, open_point, place, sandbox};
    use crate::types::{Role, Seat, secs};
    use crate::unit::UnitKind;

    /// A summary with every value in the middle of its target.
    fn on_target() -> MetricsSummary {
        use Metric::*;
        let mid = |m: Metric| Some((m.target().min + m.target().max) / 2.0);
        MetricsSummary {
            games: 40,
            game_length_mins: mid(GameLength),
            core_destroyed_pct: mid(CoreDestroyed),
            blue_win_pct: mid(BlueWinRate),
            laner_level: [mid(LanerLevelAt6), mid(LanerLevelAt16), mid(LanerLevelAt35)],
            gpm: [mid(LanerGpm), mid(JungleGpm), mid(SupportGpm)],
            first_big_item_mins: mid(FirstBigItem),
            duel_ttk_secs: ChampionKind::ALL.map(|c| (c, 9.0)).into(),
            kill_ttk_secs: mid(KillTtk),
            first_outer_tower_mins: mid(FirstOuterTower),
            gold_leader_loses_pct: mid(GoldLeaderLoses),
        }
    }

    /// A hand-built match: laners, junglers, and supports earn 350, 320, and 240 gold
    /// per minute, every champion is level 6, 11, and 18 at the minutes of
    /// `LEVEL_MINUTES` the game reaches, and buys a big item at 11:00.
    fn run(
        seed: u64,
        winner: Option<Team>,
        reason: EndReason,
        mins: f32,
        leader: Option<Team>,
    ) -> MatchMetrics {
        let gpm = Seat::ALL.map(|s| match s.role() {
            Role::Jungle => 320.0,
            Role::Support => 240.0,
            _ => 350.0,
        });
        MatchMetrics {
            seed,
            balance_version: 1,
            winner,
            reason,
            duration_secs: mins * 60.0,
            gpm,
            level_at: [std::array::from_fn(|k| {
                (LEVEL_MINUTES[k] <= mins).then_some([6, 11, 18][k])
            }); 10],
            first_big_item_secs: [Some(660.0); 10],
            kill_ttk_secs: vec![8.0, 10.0],
            first_outer_tower_secs: Some(780.0),
            gold_leader_at_15: leader,
        }
    }

    fn three_runs() -> [MatchMetrics; 3] {
        let mut a = run(
            1,
            Some(Team::Blue),
            EndReason::CoreDestroyed,
            24.0,
            Some(Team::Blue),
        );
        let mut b = run(
            2,
            Some(Team::Red),
            EndReason::CoreDestroyed,
            30.0,
            Some(Team::Blue),
        );
        let mut c = run(3, Some(Team::Blue), EndReason::TimeCap, 40.0, None);
        // Laner levels at 6 minutes: 5 in one game, 6 and 7 in the others.
        for s in Seat::ALL {
            if !matches!(s.role(), Role::Jungle | Role::Support) {
                a.level_at[s.0 as usize][0] = Some(5);
                c.level_at[s.0 as usize][0] = Some(7);
            }
        }
        // The supports of game c never buy a big item; no outer tower falls in game c.
        c.first_big_item_secs[4] = None;
        c.first_big_item_secs[9] = None;
        c.first_outer_tower_secs = None;
        b.first_outer_tower_secs = Some(900.0);
        a.kill_ttk_secs = vec![4.0];
        c.kill_ttk_secs = vec![];
        [a, b, c]
    }

    #[test]
    fn summarize_computes_medians_and_rates() {
        let s = summarize(&three_runs());
        assert_eq!(s.games, 3);
        assert_eq!(s.game_length_mins, Some(30.0));
        let two_thirds = 200.0 / 3.0;
        assert!((s.blue_win_pct.unwrap() - two_thirds).abs() < 1e-3);
        assert!((s.core_destroyed_pct.unwrap() - two_thirds).abs() < 1e-3);
        // Game c had no gold leader; of the other two, the leader lost game b.
        assert_eq!(s.gold_leader_loses_pct, Some(50.0));
        // Only game c reached 35 minutes.
        assert_eq!(s.laner_level, [Some(6.0), Some(11.0), Some(18.0)]);
        assert_eq!(s.gpm, [Some(350.0), Some(320.0), Some(240.0)]);
        assert_eq!(s.first_big_item_mins, Some(11.0));
        // Kills 4, 8, 10 s: the median is 8.
        assert_eq!(s.kill_ttk_secs, Some(8.0));
        // 13:00, 15:00, never: the median is 15:00.
        assert_eq!(s.first_outer_tower_mins, Some(15.0));
        assert!(s.duel_ttk_secs.is_empty());
    }

    #[test]
    fn summarize_without_games_or_events_has_no_values() {
        let s = summarize(&[]);
        assert_eq!(s.games, 0);
        assert_eq!(s.game_length_mins, None);
        assert_eq!(s.blue_win_pct, None);
        let mut quiet = run(1, None, EndReason::TimeCap, 40.0, None);
        quiet.kill_ttk_secs.clear();
        quiet.first_outer_tower_secs = None;
        let s = summarize(&[quiet]);
        assert_eq!(s.game_length_mins, Some(40.0));
        assert_eq!(s.core_destroyed_pct, Some(0.0));
        assert_eq!(s.blue_win_pct, None);
        assert_eq!(s.gold_leader_loses_pct, None);
        assert_eq!(s.kill_ttk_secs, None);
        assert_eq!(s.first_outer_tower_mins, None);
    }

    #[test]
    fn summarize_ignores_run_order() {
        let runs = three_runs();
        let mut shuffled = runs.clone();
        shuffled.swap(0, 2);
        shuffled.swap(1, 2);
        assert_eq!(summarize(&runs), summarize(&shuffled));
    }

    #[test]
    fn target_misses_names_each_missed_target() {
        assert!(target_misses(&on_target()).is_empty());
        let mut s = on_target();
        s.game_length_mins = Some(50.0);
        let misses = target_misses(&s);
        assert_eq!(misses.len(), 1, "{misses:?}");
        assert!(misses[0].contains("game length"), "{misses:?}");
        assert!(misses[0].contains("50.0 min"), "{misses:?}");
        s.first_outer_tower_mins = None;
        s.duel_ttk_secs[2].1 = 30.0;
        let misses = target_misses(&s);
        assert_eq!(misses.len(), 3, "{misses:?}");
        assert!(misses[1].contains("Vesper"), "{misses:?}");
        assert!(misses[2].contains("first outer tower"), "{misses:?}");
    }

    /// The side-balance target holds over 40 or more games (spec section 6.13): over
    /// fewer, the Blue win rate has no value, so it misses, and its label says why.
    #[test]
    fn side_balance_needs_40_games() {
        let mut s = on_target();
        assert_eq!(s.games, 40);
        assert!(target_misses(&s).is_empty());
        s.games = 39;
        assert_eq!(
            target_misses(&s),
            ["Blue win rate (39 games, 40 or more needed): n/a, target 40 to 60%"]
        );
    }

    /// Row `i` of `TARGETS` is keyed by the `i`-th `Metric`, and there are as many
    /// rows as metrics, so each metric has exactly one row.
    #[test]
    fn targets_are_keyed_by_metric_in_row_order() {
        use Metric::*;
        // Every metric, in declaration order. The match makes a new metric fail to
        // compile here until it is listed, and the length check then wants its row.
        let all = [
            GameLength,
            CoreDestroyed,
            BlueWinRate,
            LanerLevelAt6,
            LanerLevelAt16,
            LanerLevelAt35,
            LanerGpm,
            JungleGpm,
            SupportGpm,
            FirstBigItem,
            MirrorDuel,
            KillTtk,
            FirstOuterTower,
            GoldLeaderLoses,
        ];
        for m in all {
            match m {
                GameLength | CoreDestroyed | BlueWinRate | LanerLevelAt6 | LanerLevelAt16
                | LanerLevelAt35 | LanerGpm | JungleGpm | SupportGpm | FirstBigItem
                | MirrorDuel | KillTtk | FirstOuterTower | GoldLeaderLoses => {}
            }
        }
        assert_eq!(TARGETS.len(), all.len(), "one row per metric");
        for (i, (t, m)) in TARGETS.iter().zip(all).enumerate() {
            assert_eq!(m as usize, i, "{m:?} is listed in declaration order");
            assert_eq!(t.metric, m, "{}", t.label);
        }
    }

    #[test]
    fn measurements_cover_every_target() {
        let all = measurements(&on_target());
        for t in &TARGETS {
            assert!(all.iter().any(|m| m.target == *t), "{}", t.label);
        }
        assert_eq!(all.len(), TARGETS.len() - 1 + ChampionKind::ALL.len());
    }

    #[test]
    fn duel_ttk_is_finite_and_capped() {
        let b = Balance::default();
        let t = run_duel(&b, ChampionKind::Gravel, 6);
        assert!(t > 0.0 && t <= 60.0, "{t}");
    }

    /// Mend (Mender's W, an ally-targeted heal that may target the caster) cannot be
    /// in an `AttackUnit` cast list, yet the duel uses every ability Mender can use
    /// alone: each Mender heals herself.
    #[test]
    fn mender_duel_casts_mend() {
        let b = Balance::default();
        let mend = &b.champion(ChampionKind::Mender).abilities[Slot::W.index()];
        assert_eq!(mend.targeting, Targeting::AllyChampion);
        let (secs, g) = duel(&b, ChampionKind::Mender, 6);
        for seat in [Seat(4), Seat(9)] {
            let c = g.champion_state(seat);
            assert_eq!(c.champ, ChampionKind::Mender);
            assert!(
                c.ready_at[Slot::W.index()] > 0,
                "{seat:?} never cast Mend in {secs} s"
            );
            // Bulwark targets another ally only: there is none to cast it on.
            assert_eq!(c.ready_at[Slot::E.index()], 0);
        }
    }

    #[test]
    fn duellists_start_on_open_ground() {
        let map = crate::map::MapData::standard();
        let [blue, red] = duel_spots();
        assert!((blue.distance(red) - DUEL_DISTANCE).abs() < 0.01);
        assert_eq!(crate::map::mirror(blue), red);
        assert!(map.grid.line_of_sight(blue, red));
        for p in [blue, red] {
            assert!(map.grid.is_walkable(p) && map.grid.bush_at(p).is_none());
            // Out of reach of every tower, with room to chase and dash.
            for st in &map.structures {
                assert!(st.pos.distance(p) > 1500.0, "{:?}", st.kind);
            }
        }
    }

    #[test]
    fn collect_metrics_short_game() {
        let config = GameConfig {
            seed: 3,
            max_game_secs: 600,
            ..GameConfig::default()
        };
        let version = config.balance.version;
        let m = collect_metrics(config, 10);
        assert_eq!(m.seed, 3);
        assert_eq!(m.balance_version, version);
        assert_eq!(m.reason, EndReason::TimeCap);
        assert_eq!(m.duration_secs, 600.0);
        assert!(m.gpm.iter().all(|&g| g > 0.0), "{:?}", m.gpm);
        // The game ended before 16 minutes: it has no level at 16 or 35.
        assert!(
            (m.level_at.iter()).all(|l| l[0].is_some_and(|v| v >= 1) && l[1..] == [None, None]),
            "{:?}",
            m.level_at
        );
        assert_eq!(m.gold_leader_at_15, None);
        let s = summarize(std::slice::from_ref(&m));
        assert!(s.laner_level[0].is_some_and(|l| l >= 1.0));
        assert_eq!(
            s.laner_level[1..],
            [None, None],
            "no level from minutes never reached"
        );
    }

    /// Plays one tick and shows the result to the tracker, as `collect_metrics` does.
    fn step(g: &mut Game, t: &mut Tracker) {
        g.tick();
        t.observe(g);
    }

    #[test]
    fn kill_ttk_runs_from_the_start_of_the_engagement() {
        let mut g = sandbox();
        let mut t = Tracker::default();
        let (blue, red) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        let hit = |g: &mut Game, amount| g.apply_damage(red, amount, DamageType::True, Some(blue));
        // A poke, then more than 3 s without damage: the engagement starts later.
        hit(&mut g, 10.0);
        for _ in 0..secs(3.5) {
            step(&mut g, &mut t);
        }
        let start = g.tick;
        // Hits 3 s apart (not more) keep the engagement going.
        for _ in 0..2 {
            hit(&mut g, 10.0);
            for _ in 0..secs(3.0) {
                step(&mut g, &mut t);
            }
        }
        hit(&mut g, 10_000.0);
        step(&mut g, &mut t);
        assert!(!g.champion(Seat(5)).alive);
        assert_eq!(g.tick - 1 - start, secs(6.0));
        assert_eq!(t.kill_ttk_secs, vec![6.0]);
    }

    #[test]
    fn a_burst_kill_takes_no_time() {
        let mut g = sandbox();
        let mut t = Tracker::default();
        let (blue, red) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        step(&mut g, &mut t);
        g.apply_damage(red, 10_000.0, DamageType::True, Some(blue));
        step(&mut g, &mut t);
        assert!(!g.champion(Seat(5)).alive);
        assert_eq!(t.kill_ttk_secs, vec![0.0]);
    }

    /// One area hit that kills one champion and damages another is timed by the hits
    /// its victim took, whichever of the two the hit reached last: a burst kill long
    /// after a poke takes no time.
    #[test]
    fn an_area_kill_is_timed_by_its_victims_own_hits() {
        for (victim, other) in [(Seat(5), Seat(6)), (Seat(6), Seat(5))] {
            let mut g = sandbox();
            let mut t = Tracker::default();
            let (blue, v) = (g.champion_id(Seat(0)), g.champion_id(victim));
            let spot = open_point(0);
            place(&mut g, victim, spot);
            place(&mut g, other, spot + Vec2::new(60.0, 0.0));
            g.apply_damage(v, 10.0, DamageType::True, Some(blue));
            for _ in 0..secs(20.0) {
                step(&mut g, &mut t);
            }
            g.unit_mut(v).unwrap().hp = 1.0;
            g.zones.push(Zone {
                cast: None,
                team: Team::Blue,
                area: Area::Circle {
                    center: spot,
                    radius: 200.0,
                },
                starts_at: g.tick,
                ends_at: g.tick + 1,
                pulse_every: 1,
                next_pulse: g.tick,
                effect: ZoneEffect::Damage {
                    amount: 50.0,
                    dtype: DamageType::True,
                    on_hit: OnHit::None,
                },
                source: blue,
                follows_source: false,
            });
            step(&mut g, &mut t);
            assert!(!g.champion(victim).alive && g.champion(other).alive);
            assert!(hp(&g, g.champion_id(other)) < g.champion(other).stats.max_hp);
            assert_eq!(t.kill_ttk_secs, vec![0.0], "{victim:?} killed");
        }
    }

    /// A death ends the engagement: the first hit after the respawn begins a new one,
    /// however soon after the death it lands.
    #[test]
    fn a_death_ends_the_engagement() {
        let mut config = GameConfig::sandbox(0);
        let economy = &mut Arc::make_mut(&mut config.balance).economy;
        (economy.respawn_base_secs, economy.respawn_per_level_secs) = (1.0, 0.0);
        let mut g = Game::new(config);
        let mut t = Tracker::default();
        let (blue, red) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        let hit = |g: &mut Game, amount| g.apply_damage(red, amount, DamageType::True, Some(blue));
        for _ in 0..2 {
            hit(&mut g, 10.0);
            for _ in 0..secs(1.0) {
                step(&mut g, &mut t);
            }
            hit(&mut g, 10_000.0);
            let died = g.tick;
            step(&mut g, &mut t);
            assert!(!g.champion(Seat(5)).alive);
            while !g.champion(Seat(5)).alive {
                step(&mut g, &mut t);
            }
            assert!(g.tick - died < secs(ENGAGEMENT_GAP_SECS));
        }
        assert_eq!(t.kill_ttk_secs, vec![1.0, 1.0]);
    }

    #[test]
    fn tracker_notes_big_items_and_the_first_outer_tower() {
        let mut g = sandbox();
        let mut t = Tracker::default();
        let give = |g: &mut Game, seat: Seat, id: ItemId| {
            let c = g
                .unit_mut(g.champion_id(seat))
                .unwrap()
                .champion_mut()
                .unwrap();
            c.items[0] = Some(ItemSlot { id, count: 1 });
        };
        give(&mut g, Seat(2), ItemId::Warcleaver);
        give(&mut g, Seat(3), ItemId::Boots);
        step(&mut g, &mut t);
        assert_eq!(t.first_big_item_secs[2], Some(g.game_secs()));
        assert_eq!(t.first_big_item_secs[3], None);
        let tower = |tier: TowerTier| {
            g.units
                .iter()
                .find(|u| {
                    matches!(&u.kind, UnitKind::Structure(s)
                        if matches!(s.kind, StructureKind::Tower { tier: t, .. } if t == tier))
                })
                .unwrap()
                .id
        };
        let (inner, outer) = (tower(TowerTier::Inner), tower(TowerTier::Outer));
        g.apply_damage(inner, 1e6, DamageType::True, None);
        step(&mut g, &mut t);
        assert_eq!(t.first_outer_tower_secs, None);
        for _ in 0..10 {
            step(&mut g, &mut t);
        }
        let at = g.tick;
        g.apply_damage(outer, 1e6, DamageType::True, None);
        step(&mut g, &mut t);
        assert_eq!(t.first_outer_tower_secs, Some(at as f32 / 20.0));
    }
}
