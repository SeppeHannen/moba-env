//! Whole bot matches through the public API: determinism, and, ignored because they
//! need a release build, full-match determinism, the spec section 6.13 pacing targets,
//! and simulation speed.
//! Run the targets with `cargo test --release -- --ignored --skip bench_`, and the
//! timing test on its own with `cargo test --release -- --ignored bench_ --test-threads 1`:
//! the 80-game target test uses every core, so a timing taken beside it fails.

use moba_core::bots::{run_bot_match, run_bot_match_with};
use moba_core::champions::ChampionKind;
use moba_core::metrics::{TARGETS, collect_metrics, duel_ttk_secs, summarize, target_misses};
use moba_core::{Balance, Game, GameConfig, TICKS_PER_SEC, Tick};
use std::time::{Duration, Instant};

/// Bots decide every 10 ticks, as in `moba stats`.
const DECIDE_EVERY: u32 = 10;
/// The determinism tests play this long and hash the state every `HASH_EVERY` ticks.
const SECS: u32 = 300;
const HASH_EVERY: Tick = 100;
/// The level of the mirror duels (spec section 6.13).
const DUEL_LEVEL: u8 = 6;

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

/// Acceptance plays 80 seeds: targets met on fewer seeds are often met by luck.
#[test]
#[ignore = "release only: plays 80 full matches"]
fn bot_games_hit_targets() {
    let runs: Vec<_> = std::thread::scope(|scope| {
        let games: Vec<_> = (1..=80)
            .map(|seed| scope.spawn(move || collect_metrics(config(seed), DECIDE_EVERY)))
            .collect();
        games.into_iter().map(|g| g.join().unwrap()).collect()
    });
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
