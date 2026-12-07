//! `moba tune`: coordinate search over a fixed list of `Balance` knobs toward the
//! pacing targets (spec section 6.13).
//!
//! Every evaluation plays the same seeds, so different knob settings are compared on
//! the same games. Knobs act on a cloned `Balance` handed to the games through
//! `GameConfig::balance`; the tuner prints what it found and changes nothing else.

use crate::stats::{self, DECIDE_EVERY};
use moba_core::metrics::{MetricsSummary, TARGETS, duels, measurements, summarize};
use moba_core::{Balance, GameConfig};
use std::sync::{Arc, LazyLock};

/// One tunable number: how to read and write it on a `Balance`, and where to search.
pub struct Knob {
    pub name: &'static str,
    pub get: fn(&Balance) -> f32,
    pub set: fn(&mut Balance, f32),
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

/// A target with no measured value counts as this many range widths outside it.
pub const MISSING: f32 = 5.0;

/// The multiplier knobs scale these values, so setting one never compounds.
static DEFAULTS: LazyLock<Balance> = LazyLock::new(Balance::default);

pub const KNOBS: [Knob; 15] = [
    Knob {
        name: "minion gold (melee)",
        get: |b| b.economy.minion_gold[0],
        set: |b, v| b.economy.minion_gold[0] = v,
        min: 5.0,
        max: 50.0,
        step: 2.0,
    },
    Knob {
        name: "minion gold (caster)",
        get: |b| b.economy.minion_gold[1],
        set: |b, v| b.economy.minion_gold[1] = v,
        min: 5.0,
        max: 40.0,
        step: 2.0,
    },
    Knob {
        name: "minion gold (siege)",
        get: |b| b.economy.minion_gold[2],
        set: |b, v| b.economy.minion_gold[2] = v,
        min: 20.0,
        max: 150.0,
        step: 5.0,
    },
    Knob {
        name: "minion gold (super)",
        get: |b| b.economy.minion_gold[3],
        set: |b, v| b.economy.minion_gold[3] = v,
        min: 20.0,
        max: 150.0,
        step: 5.0,
    },
    Knob {
        name: "passive gold per second",
        get: |b| b.economy.passive_gold_per_sec,
        set: |b, v| b.economy.passive_gold_per_sec = v,
        min: 0.0,
        max: 6.0,
        step: 0.25,
    },
    Knob {
        name: "experience base",
        get: |b| b.economy.xp_base,
        set: |b, v| b.economy.xp_base = v,
        min: 50.0,
        max: 500.0,
        step: 20.0,
    },
    Knob {
        name: "experience step",
        get: |b| b.economy.xp_step,
        set: |b, v| b.economy.xp_step = v,
        min: 10.0,
        max: 300.0,
        step: 10.0,
    },
    Knob {
        name: "item cost multiplier",
        get: |b| total_cost(b) / total_cost(&DEFAULTS),
        set: |b, v| {
            for (item, default) in b.items.iter_mut().zip(&DEFAULTS.items) {
                item.cost = default.cost * v;
            }
        },
        min: 0.5,
        max: 2.0,
        step: 0.05,
    },
    Knob {
        name: "champion HP growth multiplier",
        get: |b| total_growth(b, |g| g.max_hp) / total_growth(&DEFAULTS, |g| g.max_hp),
        set: |b, v| {
            for (c, default) in b.champions.iter_mut().zip(&DEFAULTS.champions) {
                c.growth.max_hp = default.growth.max_hp * v;
            }
        },
        min: 0.25,
        max: 3.0,
        step: 0.1,
    },
    Knob {
        name: "champion AD growth multiplier",
        get: |b| total_growth(b, |g| g.ad) / total_growth(&DEFAULTS, |g| g.ad),
        set: |b, v| {
            for (c, default) in b.champions.iter_mut().zip(&DEFAULTS.champions) {
                c.growth.ad = default.growth.ad * v;
            }
        },
        min: 0.25,
        max: 3.0,
        step: 0.1,
    },
    Knob {
        name: "tower HP",
        get: |b| b.structures.tower.max_hp,
        set: |b, v| b.structures.tower.max_hp = v,
        min: 1000.0,
        max: 10000.0,
        step: 250.0,
    },
    Knob {
        name: "tower damage to champions",
        get: |b| b.structures.tower_champion_damage,
        set: |b, v| b.structures.tower_champion_damage = v,
        min: 40.0,
        max: 500.0,
        step: 20.0,
    },
    Knob {
        name: "minion HP growth",
        get: |b| b.minions.hp_growth,
        set: |b, v| b.minions.hp_growth = v,
        min: 0.0,
        max: 0.15,
        step: 0.005,
    },
    Knob {
        name: "respawn base seconds",
        get: |b| b.economy.respawn_base_secs,
        set: |b, v| b.economy.respawn_base_secs = v,
        min: 0.0,
        max: 30.0,
        step: 1.0,
    },
    Knob {
        name: "respawn seconds per level",
        get: |b| b.economy.respawn_per_level_secs,
        set: |b, v| b.economy.respawn_per_level_secs = v,
        min: 0.0,
        max: 6.0,
        step: 0.25,
    },
];

fn total_cost(b: &Balance) -> f32 {
    b.items.iter().map(|i| i.cost).sum()
}

fn total_growth(b: &Balance, stat: fn(&moba_core::stats::Stats) -> f32) -> f32 {
    b.champions.iter().map(|c| stat(&c.growth)).sum()
}

/// The sum over `TARGETS` of how far `s` lies outside each, in range widths (`MISSING`
/// for no value). A target measured several times (the duel, once per champion)
/// counts the mean of its misses; one not measured at all counts nothing.
pub fn objective(s: &MetricsSummary) -> f32 {
    let all = measurements(s);
    TARGETS
        .iter()
        .map(|t| {
            let misses: Vec<f32> = (all.iter().filter(|m| m.target == *t))
                .map(|m| m.miss().unwrap_or(MISSING))
                .collect();
            if misses.is_empty() {
                0.0
            } else {
                misses.iter().sum::<f32>() / misses.len() as f32
            }
        })
        .sum()
}

/// `moba tune`: starting from the defaults, each iteration tries every knob one step
/// up and one step down (within its bounds) and keeps the better move when it lowers
/// the objective; an iteration that moves no knob halves every step. Each evaluation
/// plays seeds 1 to `games_per_eval`. Prints progress to stderr, then the best knob
/// values and the summary there.
pub fn tune(games_per_eval: u32, iters: u32) {
    let seeds: Vec<u64> = (1..=u64::from(games_per_eval)).collect();
    let evaluate = |b: &Balance| {
        let base = GameConfig {
            balance: Arc::new(b.clone()),
            ..GameConfig::default()
        };
        let mut s = summarize(&stats::run_games(&base, &seeds, DECIDE_EVERY));
        s.duel_ttk_secs = duels(b);
        (objective(&s), s)
    };
    let mut best = Balance::default();
    let (mut best_score, mut best_summary) = evaluate(&best);
    eprintln!("defaults: objective {best_score:.3}");
    let mut steps = KNOBS.map(|k| k.step);
    for iter in 1..=iters {
        let mut moved = false;
        for (knob, &step) in KNOBS.iter().zip(&steps) {
            let here = (knob.get)(&best);
            let mut found: Option<(f32, MetricsSummary, Balance, f32)> = None;
            for v in [here + step, here - step] {
                let v = v.clamp(knob.min, knob.max);
                if v == here {
                    continue;
                }
                let mut trial = best.clone();
                (knob.set)(&mut trial, v);
                let (score, summary) = evaluate(&trial);
                if score < found.as_ref().map_or(best_score, |f| f.0) {
                    found = Some((score, summary, trial, v));
                }
            }
            if let Some((score, summary, trial, v)) = found {
                eprintln!(
                    "iteration {iter}: {} {here:.3} -> {v:.3}, objective {score:.3}",
                    knob.name
                );
                (best, best_score, best_summary, moved) = (trial, score, summary, true);
            }
        }
        if !moved {
            steps.iter_mut().for_each(|s| *s /= 2.0);
            eprintln!("iteration {iter}: no knob moved, halving the steps");
        }
    }
    println!(
        "best objective {best_score:.3} after {iters} iterations, {games_per_eval} games per evaluation (seeds 1 to {games_per_eval})"
    );
    let width = KNOBS.iter().map(|k| k.name.len()).max().unwrap_or(0);
    println!("{:width$}  {:>10}  {:>10}", "knob", "default", "best");
    for k in &KNOBS {
        let (default, found) = ((k.get)(&DEFAULTS), (k.get)(&best));
        println!("{:width$}  {default:>10.3}  {found:>10.3}", k.name);
    }
    println!();
    stats::print_summary(&best_summary);
}

#[cfg(test)]
mod tests {
    use super::*;
    use moba_core::champions::ChampionKind;
    use moba_core::items::ItemId;
    use moba_core::metrics::Metric::{self, *};

    fn on_target() -> MetricsSummary {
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

    #[test]
    fn tune_objective_zero_inside_targets() {
        let mut s = on_target();
        assert_eq!(objective(&s), 0.0);
        // At the edges of the ranges is still inside.
        s.game_length_mins = Some(GameLength.target().max);
        s.duel_ttk_secs[0].1 = MirrorDuel.target().min;
        assert_eq!(objective(&s), 0.0);
        // 5 minutes past a 10-minute range is half a range width out.
        s.game_length_mins = Some(40.0);
        assert!((objective(&s) - 0.5).abs() < 1e-6);
        s.kill_ttk_secs = None;
        assert!((objective(&s) - (0.5 + MISSING)).abs() < 1e-6);
    }

    #[test]
    fn tune_knob_setters_round_trip() {
        assert_eq!(KNOBS.len(), 15);
        let default = Balance::default();
        for k in &KNOBS {
            let start = (k.get)(&default);
            assert!(
                k.min <= start && start <= k.max,
                "{} starts at {start}",
                k.name
            );
            assert!(k.step > 0.0 && k.step < k.max - k.min, "{}", k.name);
            for v in [k.min, k.min + k.step, (k.min + k.max) / 2.0, k.max] {
                let mut b = Balance::default();
                (k.set)(&mut b, v);
                let got = (k.get)(&b);
                assert!(
                    (got - v).abs() <= 1e-5 * v.abs().max(1.0),
                    "{}: set {v}, got {got}",
                    k.name
                );
            }
        }
    }

    #[test]
    fn knobs_change_only_their_own_number() {
        let default = Balance::default();
        for (i, k) in KNOBS.iter().enumerate() {
            let mut b = Balance::default();
            (k.set)(&mut b, k.max);
            assert_ne!(b, default, "{}", k.name);
            for (j, other) in KNOBS.iter().enumerate() {
                if i != j {
                    assert_eq!(
                        (other.get)(&b),
                        (other.get)(&default),
                        "{} moved {}",
                        k.name,
                        other.name
                    );
                }
            }
        }
    }

    #[test]
    fn multiplier_knobs_scale_the_defaults() {
        let knob = |name: &str| KNOBS.iter().find(|k| k.name == name).unwrap();
        for name in [
            "item cost multiplier",
            "champion HP growth multiplier",
            "champion AD growth multiplier",
        ] {
            let k = knob(name);
            let mut once = Balance::default();
            (k.set)(&mut once, 1.2);
            let mut twice = once.clone();
            (k.set)(&mut twice, 1.2);
            assert_eq!(once, twice, "{name} compounds");
        }
        let mut b = Balance::default();
        (knob("item cost multiplier").set)(&mut b, 1.5);
        let d = Balance::default();
        for id in [ItemId::Warcleaver, ItemId::Boots] {
            assert_eq!(b.item(id).cost, d.item(id).cost * 1.5);
        }
        (knob("champion HP growth multiplier").set)(&mut b, 2.0);
        for (c, dc) in b.champions.iter().zip(&d.champions) {
            assert_eq!(c.growth.max_hp, dc.growth.max_hp * 2.0);
            assert_eq!(c.growth.ad, dc.growth.ad);
        }
    }
}
