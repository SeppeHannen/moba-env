//! Whole bot matches through the public API: determinism, and, ignored because they
//! need a release build, full-match determinism, the golden match hash, the spec
//! section 6.13 pacing targets, and simulation speed.
//! Run the targets with `cargo test --release -- --ignored --skip bench_`, and the
//! timing test on its own with `cargo test --release -- --ignored bench_ --test-threads 1`:
//! the 400-game target test uses every core, so a timing taken beside it fails.

use moba_core::bots::{run_bot_match, run_bot_match_with};
use moba_core::champions::ChampionKind;
use moba_core::metrics::{
    MatchMetrics, TARGETS, collect_metrics, duel_ttk_secs, summarize, target_misses,
};
use moba_core::{Balance, Game, GameConfig, TICKS_PER_SEC, Tick};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Bots decide every 10 ticks, as in `moba stats`.
const DECIDE_EVERY: u32 = 10;
/// The determinism tests play this long and hash the state every `HASH_EVERY` ticks.
const SECS: u32 = 300;
const HASH_EVERY: Tick = 100;
/// The level of the mirror duels (spec section 6.13).
const DUEL_LEVEL: u8 = 6;
/// The final state hash of the default bot match for seed 1. It changes only with a
/// deliberate rule or balance change, and the commit that changes it says why.
pub const GOLDEN_SEED1_HASH: u64 = 0x389b_4373_e3a9_212f;

fn config(seed: u64) -> GameConfig {
    GameConfig {
        seed,
        ..GameConfig::default()
    }
}

/// The state hash every `HASH_EVERY` ticks of a bot match under `config`, and the
/// finished game.
fn play(config: GameConfig) -> (Vec<u64>, Game) {
    let mut out = Vec::new();
    let game = run_bot_match_with(config, DECIDE_EVERY, &mut |g| {
        if g.tick.is_multiple_of(HASH_EVERY) {
            out.push(g.state_hash());
        }
    });
    (out, game)
}

/// The state hash every `HASH_EVERY` ticks of a bot match capped at `SECS`.
fn hashes(seed: u64) -> Vec<u64> {
    let capped = GameConfig {
        max_game_secs: SECS,
        ..config(seed)
    };
    let (out, game) = play(capped);
    assert_eq!(game.tick, SECS * TICKS_PER_SEC, "the match ran to the cap");
    out
}

#[test]
fn same_seed_same_hashes() {
    let a = hashes(1);
    assert_eq!(a.len() as u32, SECS * TICKS_PER_SEC / HASH_EVERY);
    assert_eq!(a, hashes(1));
}

#[test]
fn different_seeds_diverge() {
    assert_ne!(hashes(1).last(), hashes(2).last());
}

/// A whole default match, played twice, agrees hash for hash, and at the end on its
/// final state, length, and outcome.
#[test]
#[ignore = "release only: plays two full matches"]
fn same_seed_same_full_match() {
    let full = || {
        let (hashes, game) = play(config(1));
        (hashes, game.state_hash(), game.tick, game.outcome)
    };
    let a = full();
    assert!(a.3.is_some(), "the match finished");
    assert_eq!(a, full());
}

/// The default seed 1 match ends on `GOLDEN_SEED1_HASH` on every platform; a
/// mismatch between platforms is a determinism bug, not a constant to change.
#[test]
#[ignore = "release only: plays a full match"]
fn golden_full_match_hash() {
    let game = run_bot_match(config(1), DECIDE_EVERY);
    assert!(game.outcome.is_some(), "the match finished");
    let hash = game.state_hash();
    assert_eq!(hash, GOLDEN_SEED1_HASH, "final hash {hash:#018x}");
}

/// The metrics of one bot match per seed in `1..=last`, played on
/// `available_parallelism` threads and returned in seed order.
fn metrics_for_seeds(last: u64) -> Vec<MatchMetrics> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = AtomicU64::new(1);
    let mut runs: Vec<MatchMetrics> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut played = Vec::new();
                    loop {
                        let seed = next.fetch_add(1, Ordering::Relaxed);
                        if seed > last {
                            return played;
                        }
                        played.push(collect_metrics(config(seed), DECIDE_EVERY));
                    }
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

/// Acceptance plays seeds 1 to 400. Over 80 seeds the shares scatter by about 6
/// points around their values over many seeds (the Blue win rate, how often the gold
/// leader loses) and the medians move too (the first outer tower by up to a minute),
/// so a gate on 80 seeds passes or fails by the draw.
#[test]
#[ignore = "release only: plays 400 full matches"]
fn bot_games_hit_targets() {
    let runs = metrics_for_seeds(400);
    assert_eq!(runs.len(), 400);
    let mut s = summarize(&runs);
    let b = Balance::default();
    s.duel_ttk_secs = ChampionKind::ALL
        .map(|c| (c, duel_ttk_secs(&b, c, DUEL_LEVEL)))
        .to_vec();
    let misses = target_misses(&s);
    assert!(misses.is_empty(), "{misses:#?}");
}

#[test]
#[ignore = "release only: plays a sandbox duel per champion"]
fn duels_hit_target() {
    let target = TARGETS
        .iter()
        .find(|t| t.metric.starts_with("mirror duel"))
        .unwrap();
    let b = Balance::default();
    for c in ChampionKind::ALL {
        let secs = duel_ttk_secs(&b, c, DUEL_LEVEL);
        assert!(
            (target.min..=target.max).contains(&secs),
            "{c:?}: {secs} s, target {}",
            target.range()
        );
    }
}

#[test]
#[ignore = "release only: timing"]
fn bench_bot_game_is_fast() {
    let start = Instant::now();
    let game = run_bot_match(config(1), DECIDE_EVERY);
    let took = start.elapsed();
    assert!(game.outcome.is_some());
    assert!(
        took < Duration::from_secs(2),
        "one full match took {took:?}"
    );
}
