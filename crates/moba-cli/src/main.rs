mod render;

use clap::{Parser, Subcommand};
use moba_core::map::MapData;
use std::path::PathBuf;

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
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Version => println!("moba {}", env!("CARGO_PKG_VERSION")),
        Command::RenderMap { out } => {
            let svg = render::render_map_svg(&MapData::standard());
            if let Err(e) = std::fs::write(&out, svg) {
                eprintln!("error: cannot write {}: {e}", out.display());
                std::process::exit(1);
            }
            println!("wrote {}", out.display());
        }
    }
}
