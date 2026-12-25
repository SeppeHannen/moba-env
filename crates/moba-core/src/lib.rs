pub mod abilities;
pub mod balance;
pub mod bots;
pub mod champions;
pub mod combat;
mod controller;
pub mod economy;
pub mod effects;
pub mod events;
pub mod game;
pub mod hash;
pub mod items;
pub mod jungle;
pub mod kit_text;
pub mod map;
pub mod math;
pub mod metrics;
pub mod minions;
mod obs_id;
pub mod observe;
pub mod orders;
pub mod practice;
pub mod presentation;
pub mod rng;
mod sha256;
mod state_hash;
pub mod stats;
pub mod structures;
#[cfg(test)]
mod testkit;
mod ties;
pub mod types;
pub mod unit;
pub mod vision;
mod walking;

pub use balance::Balance;
pub use bots::BotSeats;
pub use events::Event;
pub use game::{EndReason, Game, GameConfig, Outcome, TeamStats};
pub use hash::StateHasher;
pub use math::Vec2;
pub use orders::{Action, Command, Reject, StandingOrder};
pub use rng::Rng;
pub use types::*;

/// The version of the game's rules, for replay headers: bumped with every change to how
/// a match plays out, so a replay names the rules it was played under and an engine
/// that plays them differently says so instead of failing to reproduce it. Bump it
/// together with `GOLDEN_SEED1_HASH` in `tests/full_game.rs`, whose test holds the two
/// together; the balance and the map have versions of their own besides.
pub const RULES_VERSION: u32 = 3;

/// The README's Rust examples, run as doctests so they cannot fall out of date.
#[cfg(doctest)]
#[doc = include_str!("../../../README.md")]
struct ReadmeDoctests;
