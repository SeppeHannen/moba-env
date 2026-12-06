//! Observed unit ids: the unit ids a team's observations show and its seats' commands
//! use (`Game::observe`, `Game::issue_observed`).
//!
//! Internal ids count every spawn, hidden ones included, so they would leak hidden
//! events: an enemy ward placed in fog shifts the ids of everything spawned after it.
//! Instead each team numbers units in the order it first sees them (own units and
//! structures when they spawn; units first seen together in `ties::observable_key`
//! order, by what the team sees of them), and a unit's observed id is that number under a keyed
//! permutation of `u32`: a four-round Feistel network on two 16-bit halves, with round
//! keys drawn by SplitMix64 from the team's key (`rng::derive_seed`). So an observed id
//! never changes, depends only on what the team has seen, says nothing about spawn
//! order, and differs between the teams. The keys appear in no observation.

use crate::events::Event;
use crate::game::Game;
use crate::hash::StateHasher;
use crate::orders::{Action, CastTarget, Command, StandingOrder};
use crate::rng::{Rng, derive_seed};
use crate::state_hash::Fingerprint;
use crate::types::{Team, UnitId};
use std::collections::BTreeMap;

/// The `derive_seed` domain of each team's keys.
const DOMAIN: [&str; 2] = ["moba/obs-id/blue", "moba/obs-id/red"];

/// What an id the team never saw translates to: no unit ever gets it (ids would have
/// to count past four billion spawns), so commands naming it are refused exactly as
/// for any unit the team cannot see.
const NO_UNIT: UnitId = UnitId(u32::MAX);

/// The units one team has seen, in the order it first saw them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sightings {
    first_seen: Vec<UnitId>,
    /// Each unit's position in `first_seen`.
    index: BTreeMap<UnitId, u32>,
}

impl Sightings {
    /// Records that the team sees `id`; only its first sighting counts.
    pub(crate) fn note(&mut self, id: UnitId) {
        let next = self.first_seen.len() as u32;
        if let std::collections::btree_map::Entry::Vacant(e) = self.index.entry(id) {
            e.insert(next);
            self.first_seen.push(id);
        }
    }
}

impl Fingerprint for Sightings {
    /// The first-seen order; `index` is its inverse.
    fn fingerprint(&self, h: &mut StateHasher) {
        let Sightings {
            first_seen,
            index: _,
        } = self;
        first_seen.fingerprint(h);
    }
}

/// The permutation's round keys for `team` in a game with `seed`.
pub(crate) fn round_keys(seed: u64, team: Team) -> [u32; 4] {
    let mut rng = Rng::new(derive_seed(seed, DOMAIN[team.index()]));
    std::array::from_fn(|_| (rng.next_u64() >> 32) as u32)
}

/// The Feistel round function: mixes a 16-bit half with a round key.
fn round(half: u16, key: u32) -> u16 {
    let mut z = (u32::from(half) ^ key).wrapping_mul(0x9E37_79B1);
    z ^= z >> 15;
    z = z.wrapping_mul(0x85EB_CA6B);
    (z >> 16) as u16
}

/// A keyed bijection on `u32`; `unpermute` is its inverse.
pub(crate) fn permute(keys: &[u32; 4], x: u32) -> u32 {
    let (mut l, mut r) = ((x >> 16) as u16, x as u16);
    for &k in keys {
        (l, r) = (r, l ^ round(r, k));
    }
    (u32::from(l) << 16) | u32::from(r)
}

pub(crate) fn unpermute(keys: &[u32; 4], y: u32) -> u32 {
    let (mut l, mut r) = ((y >> 16) as u16, y as u16);
    for &k in keys.iter().rev() {
        (l, r) = (r ^ round(l, k), l);
    }
    (u32::from(l) << 16) | u32::from(r)
}

/// Translates between internal ids and one team's observed ids.
pub(crate) struct TeamIds<'a> {
    keys: [u32; 4],
    sightings: &'a Sightings,
}

impl<'a> TeamIds<'a> {
    pub(crate) fn new(game: &'a Game, team: Team) -> TeamIds<'a> {
        TeamIds {
            keys: round_keys(game.config.seed, team),
            sightings: &game.sightings[team.index()],
        }
    }

    /// The team's id for unit `id`. Every unit the team sees, and every unit it ever
    /// targeted, has been seen; asking for any other is a bug, which debug builds
    /// panic on and release builds map past every sighting.
    pub(crate) fn view(&self, id: UnitId) -> UnitId {
        let index = self.sightings.index.get(&id).copied();
        debug_assert!(index.is_some(), "{id:?} was never seen by the team");
        UnitId(permute(&self.keys, index.unwrap_or(u32::MAX)))
    }

    /// The internal id behind the team's id `id`; `NO_UNIT` for an id it never saw.
    pub(crate) fn internal(&self, id: UnitId) -> UnitId {
        let index = unpermute(&self.keys, id.0) as usize;
        self.sightings
            .first_seen
            .get(index)
            .copied()
            .unwrap_or(NO_UNIT)
    }
}

/// `order` with each unit id it names mapped through `f`.
pub(crate) fn map_order(order: StandingOrder, f: impl Fn(UnitId) -> UnitId) -> StandingOrder {
    match order {
        StandingOrder::AttackUnit { target, cast } => StandingOrder::AttackUnit {
            target: f(target),
            cast,
        },
        StandingOrder::Hold
        | StandingOrder::MoveTo(_)
        | StandingOrder::AttackMove(_)
        | StandingOrder::Farm(_)
        | StandingOrder::Push(_)
        | StandingOrder::ClearCamp(_)
        | StandingOrder::TakeObjective(_)
        | StandingOrder::Follow(_)
        | StandingOrder::Retreat => order,
    }
}

/// `cmd` with each unit id it names mapped through `f`.
pub(crate) fn map_command(cmd: Command, f: impl Fn(UnitId) -> UnitId) -> Command {
    match cmd {
        Command::Order(order) => Command::Order(map_order(order, f)),
        Command::Act(Action::Cast {
            slot,
            target: CastTarget::Unit(id),
        }) => Command::Act(Action::Cast {
            slot,
            target: CastTarget::Unit(f(id)),
        }),
        Command::Act(Action::Smite(id)) => Command::Act(Action::Smite(f(id))),
        // Every field is bound by name, so a field added later fails to compile here
        // until it is mapped or listed.
        Command::Act(
            Action::Cast {
                slot: _,
                target: CastTarget::None | CastTarget::Point(_),
            }
            | Action::Flash(_)
            | Action::Heal
            | Action::Recall
            | Action::Buy(_)
            | Action::Sell(_)
            | Action::UsePotion
            | Action::LevelUp(_)
            | Action::PlaceWard { pos: _, kind: _ }
            | Action::Ping { pos: _, kind: _ },
        ) => cmd,
    }
}

/// An announcement as observed. No event names a unit today; one that does must map
/// its ids here. Fields are bound by name, as in `map_command`.
pub(crate) fn observed_event(e: &Event) -> Event {
    match e {
        Event::ChampionKilled {
            victim: _,
            killer: _,
            assists: _,
        }
        | Event::StructureDestroyed {
            team: _,
            kind: _,
            by: _,
        }
        | Event::ObjectiveSpawned(_)
        | Event::ObjectiveKilled {
            objective: _,
            team: _,
            by: _,
        }
        | Event::BarracksRespawned { team: _, lane: _ }
        | Event::GameOver(_) => e.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permutation_round_trips_and_is_a_bijection() {
        let keys = round_keys(7, Team::Blue);
        let mut seen: Vec<u32> = (0..=u16::MAX as u32).map(|x| permute(&keys, x)).collect();
        for (x, &y) in seen.iter().enumerate() {
            assert_eq!(unpermute(&keys, y), x as u32);
        }
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 1 << 16, "no two inputs share an output");
        for x in [u32::MAX, 0x8000_0000, 0x1234_5678, 0xFFFF_0000] {
            assert_eq!(unpermute(&keys, permute(&keys, x)), x);
        }
    }

    #[test]
    fn keys_differ_by_team_and_seed() {
        assert_ne!(round_keys(7, Team::Blue), round_keys(7, Team::Red));
        assert_ne!(round_keys(7, Team::Blue), round_keys(8, Team::Blue));
        // Small inputs, such as the first units a team sees, land far apart.
        let keys = round_keys(7, Team::Blue);
        let small: Vec<u32> = (0..4).map(|x| permute(&keys, x)).collect();
        assert!(small.iter().all(|&y| y > u32::from(u16::MAX)), "{small:?}");
    }

    /// Computed in Python from the documented derivation: SHA-256 for the team's key,
    /// SplitMix64 for the round keys, then the Feistel network.
    #[test]
    fn obs_id_permutation_known_answers() {
        let first5 = |team| {
            let keys = round_keys(1, team);
            (0..5).map(|i| permute(&keys, i)).collect::<Vec<u32>>()
        };
        assert_eq!(
            first5(Team::Blue),
            [
                0x7280_b045,
                0x2e58_0c0f,
                0x1008_d522,
                0xf163_69e9,
                0x795d_0494
            ]
        );
        assert_eq!(
            first5(Team::Red),
            [
                0x0cf4_4fb0,
                0x0290_8d06,
                0x5b70_beac,
                0xd771_f3bf,
                0x81e7_f36d
            ]
        );
    }

    #[test]
    fn round_keys_use_the_documented_domains() {
        for (team, domain) in [
            (Team::Blue, "moba/obs-id/blue"),
            (Team::Red, "moba/obs-id/red"),
        ] {
            let mut rng = Rng::new(derive_seed(7, domain));
            let expected: [u32; 4] = std::array::from_fn(|_| (rng.next_u64() >> 32) as u32);
            assert_eq!(round_keys(7, team), expected, "{team:?}");
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "never seen")]
    fn viewing_a_unit_the_team_never_saw_panics_in_debug() {
        let mut g = crate::testkit::sandbox();
        let fog = g.map.landmark("red north jungle").unwrap().pos;
        let hidden = crate::testkit::spawn_dummy(&mut g, Some(Team::Red), fog, 100.0);
        TeamIds::new(&g, Team::Blue).view(hidden);
    }
}
