mod render;
mod stats;
mod tune;

use clap::{Parser, Subcommand};
use moba_core::bots::run_bot_match;
use moba_core::map::MapData;
use moba_core::{EndReason, GameConfig, Seat};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser)]
#[command(name = "moba", about = "MOBA reinforcement-learning environment")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the version
    Version,
    /// Render the standard map to an SVG file
    RenderMap {
        /// Output path
        #[arg(long, default_value = "map.svg")]
        out: PathBuf,
    },
    /// Play one bot match and print the result
    Run {
        #[arg(long)]
        seed: u64,
        /// Ticks between each bot's decisions
        #[arg(long, default_value_t = stats::DECIDE_EVERY, value_parser = clap::value_parser!(u32).range(1..))]
        decide_every: u32,
    },
    /// Play bot matches in parallel and summarize them against the pacing targets;
    /// exits with 1 if any target is missed
    Stats {
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        games: u32,
        #[arg(long, default_value_t = 1)]
        seed_start: u64,
        /// Ticks between each bot's decisions
        #[arg(long, default_value_t = stats::DECIDE_EVERY, value_parser = clap::value_parser!(u32).range(1..))]
        decide_every: u32,
    },
    /// Search balance knobs toward the pacing targets and print the best values found
    Tune {
        /// Bot matches per evaluation (seeds 1 to N)
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        games_per_eval: u32,
        /// Search iterations, each trying every knob once
        #[arg(long)]
        iters: u32,
    },
    /// Play a bot match to a time and draw it, with Blue's fog of war, to an SVG file
    RenderState {
        #[arg(long)]
        seed: u64,
        /// Game seconds to play (the match may end sooner)
        #[arg(long)]
        at: u32,
        /// Output path
        #[arg(long, default_value = "state.svg")]
        out: PathBuf,
    },
    /// Time bot matches played one after another
    Bench {
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..))]
        games: u32,
    },
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Version => println!("moba {}", env!("CARGO_PKG_VERSION")),
        Command::RenderMap { out } => write(&out, &render::render_map_svg(&MapData::standard())),
        Command::Run { seed, decide_every } => run(seed, decide_every),
        Command::Stats {
            games,
            seed_start,
            decide_every,
        } => {
            if !stats::stats(games, seed_start, decide_every) {
                std::process::exit(1);
            }
        }
        Command::Tune {
            games_per_eval,
            iters,
        } => tune::tune(games_per_eval, iters),
        Command::RenderState { seed, at, out } => {
            let config = GameConfig {
                seed,
                max_game_secs: at.min(GameConfig::default().max_game_secs),
                ..GameConfig::default()
            };
            let game = run_bot_match(config, stats::DECIDE_EVERY);
            write(&out, &render::render_state_svg(&game));
        }
        Command::Bench { games } => bench(games),
    }
}

/// Writes `contents` to `out`, or exits with 1 saying why it could not.
fn write(out: &Path, contents: &str) {
    if let Err(e) = std::fs::write(out, contents) {
        eprintln!("error: cannot write {}: {e}", out.display());
        std::process::exit(1);
    }
    println!("wrote {}", out.display());
}

/// Game seconds as minutes and seconds.
fn clock(secs: f32) -> String {
    let s = secs as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// `moba run`: one bot match with its result and a line per seat.
fn run(seed: u64, decide_every: u32) {
    let config = GameConfig {
        seed,
        ..GameConfig::default()
    };
    let version = config.balance.version;
    let game = run_bot_match(config, decide_every);
    let outcome = game.outcome.expect("bot matches play to an outcome");
    let result = outcome
        .winner
        .map_or_else(|| "draw".to_string(), |t| format!("{t:?} wins"));
    let reason = match outcome.reason {
        EndReason::CoreDestroyed => "core destroyed",
        EndReason::TimeCap => "time cap",
    };
    println!(
        "seed {seed}: {result} ({reason}) at {}, balance version {version}",
        clock(game.game_secs())
    );
    println!();
    println!(
        "{:<4}  {:<4}  {:<7}  {:<8}  {:>8}  {:>7}  {:>6}  {:>5}",
        "seat", "team", "role", "champion", "K/D/A", "minions", "gold", "level"
    );
    for seat in Seat::ALL {
        let c = game.champion_state(seat);
        let kda = format!("{}/{}/{}", c.log.kills, c.log.deaths, c.log.assists);
        println!(
            "{:<4}  {:<4}  {:<7}  {:<8}  {kda:>8}  {:>7}  {:>6.0}  {:>5}",
            seat.0,
            format!("{:?}", seat.team()),
            format!("{:?}", seat.role()),
            format!("{:?}", c.champ),
            c.log.minion_kills,
            c.log.gold_earned,
            c.level
        );
    }
}

/// `moba bench`: plays `games` default bot matches (seeds 1 to `games`) one after
/// another and prints the simulation speed.
fn bench(games: u32) {
    let (start, mut ticks) = (Instant::now(), 0u64);
    for seed in 1..=u64::from(games) {
        let config = GameConfig {
            seed,
            ..GameConfig::default()
        };
        let game_start = Instant::now();
        let game = run_bot_match(config, stats::DECIDE_EVERY);
        println!(
            "seed {seed}: {} of game in {:.2} s",
            clock(game.game_secs()),
            game_start.elapsed().as_secs_f64()
        );
        ticks += u64::from(game.tick);
    }
    let wall = start.elapsed().as_secs_f64();
    println!(
        "{games} games: {:.0} ticks per second, {:.2} s per game",
        ticks as f64 / wall,
        wall / f64::from(games)
    );
}
