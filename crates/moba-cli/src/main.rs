use clap::{Parser, Subcommand};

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
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Version => println!("moba {}", env!("CARGO_PKG_VERSION")),
    }
}
