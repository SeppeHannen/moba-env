//! Whole bot matches through the public API: determinism, and, ignored because they
//! need a release build, full-match determinism, the golden match hash, the spec
//! section 6.13 pacing targets, and simulation speed.
//! Run the targets with `cargo test --release -- --ignored --skip bench_`, and the
//! timing test on its own with `cargo test --release -- --ignored bench_ --test-threads 1`:
//! the 400-game target test uses every core, so a timing taken beside it fails.

use moba_core::bots::{run_bot_match, run_bot_match_with};
use moba_core::metrics::{MatchMetrics, Metric, collect_metrics, duels, summarize, target_misses};
use moba_core::{Balance, BotSeats, Game, GameConfig, RULES_VERSION, Seat, TICKS_PER_SEC, Tick};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Bots decide every 10 ticks, as in `moba stats`.
const DECIDE_EVERY: u32 = 10;
/// The determinism tests play this long and hash the state every `HASH_EVERY` ticks.
const SECS: u32 = 300;
const HASH_EVERY: Tick = 100;
/// The final state hash of the default bot match for seed 1. It changes only with a
/// deliberate rule or balance change, and the commit that changes it says why and
/// bumps `RULES_VERSION` with it (`golden_hash_changes_with_the_rules_version`).
pub const GOLDEN_SEED1_HASH: u64 = 0xbc04_821e_8960_75b3;
/// Every rules version with the golden hash it was pinned at, oldest first. A new
/// golden hash comes with a new rules version, appended here.
const GOLDEN_HISTORY: &[(u32, u64)] = &[
    (1, 0xf131_b8d0_26f8_e5ff),
    (2, 0x48dd_e5c7_1523_78d6),
    (3, 0xbc04_821e_8960_75b3),
];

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

/// `BotSeats` for every seat, driven by hand as a harness drives it, plays the same
/// seed 1 match, capped at `SECS`, as `run_bot_match`: hash for hash, to the same
/// final hash.
#[test]
fn bot_seats_for_all_equals_run_bot_match() {
    let capped = GameConfig {
        max_game_secs: SECS,
        ..config(1)
    };
    let mut game = Game::new(capped.clone());
    let mut seats = BotSeats::for_seats(&game, DECIDE_EVERY, &Seat::ALL);
    let mut by_hand = Vec::new();
    while game.outcome.is_none() {
        seats.decide(&mut game);
        game.tick();
        if game.tick.is_multiple_of(HASH_EVERY) {
            by_hand.push(game.state_hash());
        }
    }
    let (hashes, played) = play(capped);
    assert_eq!(by_hand, hashes);
    assert_eq!(game.state_hash(), played.state_hash());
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

/// `GOLDEN_SEED1_HASH` and `RULES_VERSION` change together, so a replay's rules version
/// names the rules it was played under: the newest entry of `GOLDEN_HISTORY` is the
/// pair, and no hash or version comes twice.
#[test]
fn golden_hash_changes_with_the_rules_version() {
    let newest = GOLDEN_HISTORY.last().copied();
    assert_eq!(
        newest,
        Some((RULES_VERSION, GOLDEN_SEED1_HASH)),
        "GOLDEN_SEED1_HASH is {GOLDEN_SEED1_HASH:#018x} under RULES_VERSION {RULES_VERSION}, \
         and GOLDEN_HISTORY ends at {newest:x?}: a new golden hash needs RULES_VERSION \
         bumped, and the pair appended to GOLDEN_HISTORY"
    );
    for pair in GOLDEN_HISTORY.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "GOLDEN_HISTORY's versions rise: {pair:x?}"
        );
    }
    for (i, (_, hash)) in GOLDEN_HISTORY.iter().enumerate() {
        assert!(
            GOLDEN_HISTORY[..i]
                .iter()
                .all(|(_, earlier)| earlier != hash),
            "GOLDEN_HISTORY pins {hash:#018x} twice: a rules version bump changes the hash"
        );
    }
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
    s.duel_ttk_secs = duels(&Balance::default());
    let misses = target_misses(&s);
    assert!(misses.is_empty(), "{misses:#?}");
}

#[test]
#[ignore = "release only: plays a sandbox duel per champion"]
fn duels_hit_target() {
    let target = Metric::MirrorDuel.target();
    for (c, secs) in duels(&Balance::default()) {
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
