//! `moba stats`: many bot games in parallel, summarized against the pacing targets.

use moba_core::champions::ChampionKind;
use moba_core::metrics::{
    MatchMetrics, MetricsSummary, collect_metrics, duel_ttk_secs, measurements, summarize,
    target_misses,
};
use moba_core::{Balance, GameConfig};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How often bots decide in `moba stats` and `moba tune` games by default, in ticks.
pub const DECIDE_EVERY: u32 = 10;
/// The level of the mirror duels (spec section 6.13).
const DUEL_LEVEL: u8 = 6;

/// Plays one bot game per seed (`base` with that seed), one per thread on
/// `available_parallelism` threads, and returns their metrics in seed order, so the
/// result does not depend on how the threads were scheduled.
pub fn run_games(base: &GameConfig, seeds: &[u64], decide_every: u32) -> Vec<MatchMetrics> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(seeds.len());
    let next = AtomicUsize::new(0);
    let mut runs: Vec<MatchMetrics> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut played = Vec::new();
                    while let Some(&seed) = seeds.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let config = GameConfig {
                            seed,
                            ..base.clone()
                        };
                        played.push(collect_metrics(config, decide_every));
                    }
                    played
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("a game thread panicked"))
            .collect()
    });
    runs.sort_by_key(|m| m.seed);
    runs
}

/// Each champion's level 6 mirror duel time-to-kill under `balance`.
pub fn duels(balance: &Balance) -> Vec<(ChampionKind, f32)> {
    ChampionKind::ALL
        .into_iter()
        .map(|c| (c, duel_ttk_secs(balance, c, DUEL_LEVEL)))
        .collect()
}

/// Prints `s` as a table, every value against its target, then the target misses.
/// Returns whether every target was met.
pub fn print_summary(s: &MetricsSummary) -> bool {
    let rows = measurements(s);
    let shown: Vec<(String, String)> = (rows.iter())
        .map(|m| (m.target.show(m.value), m.target.range()))
        .collect();
    let label_w = rows.iter().map(|m| m.label.len()).max().unwrap_or(0);
    let value_w = shown.iter().map(|(v, _)| v.len()).max().unwrap_or(0);
    let range_w = shown.iter().map(|(_, r)| r.len()).max().unwrap_or(0);
    println!(
        "{:label_w$}  {:>value_w$}  {:range_w$}  status",
        "metric", "value", "target"
    );
    for (m, (value, range)) in rows.iter().zip(&shown) {
        let status = if m.miss() == Some(0.0) { "ok" } else { "MISS" };
        println!(
            "{:label_w$}  {value:>value_w$}  {range:range_w$}  {status}",
            m.label
        );
    }
    let misses = target_misses(s);
    println!();
    if misses.is_empty() {
        println!("every target met");
    } else {
        println!("target misses ({}):", misses.len());
        for line in &misses {
            println!("  {line}");
        }
    }
    misses.is_empty()
}

/// `moba stats`: plays `games` bot games from seed `seed_start` on and prints their
/// summary with the level 6 duel times. Returns whether every target was met.
pub fn stats(games: u32, seed_start: u64, decide_every: u32) -> bool {
    let base = GameConfig::default();
    let seeds: Vec<u64> = (0..u64::from(games))
        .map(|i| seed_start.wrapping_add(i))
        .collect();
    let mut summary = summarize(&run_games(&base, &seeds, decide_every));
    summary.duel_ttk_secs = duels(&base.balance);
    println!(
        "{games} bot games (seeds {} to {}), bots deciding every {decide_every} ticks, balance version {}",
        seeds[0],
        seeds[seeds.len() - 1],
        base.balance.version
    );
    println!();
    print_summary(&summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moba_core::metrics::collect_metrics;

    #[test]
    fn parallel_runs_come_back_in_seed_order() {
        let base = GameConfig {
            max_game_secs: 30,
            ..GameConfig::default()
        };
        let runs = run_games(&base, &[5, 2, 9], 10);
        assert_eq!(runs.iter().map(|m| m.seed).collect::<Vec<_>>(), [2, 5, 9]);
        for m in &runs {
            let config = GameConfig {
                seed: m.seed,
                ..base.clone()
            };
            assert_eq!(*m, collect_metrics(config, 10));
        }
    }
}
