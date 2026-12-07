//! Orders and same-tick tie-breaks that nothing hidden can sway.
//!
//! Internal unit ids count every spawn, hidden ones included, so nothing a team can
//! observe is ordered by them; `observable_key` orders units by what anyone who sees
//! them observes instead. And a shared random stream would couple every draw to all
//! earlier ones, so a tie broken in fog would change a later one in plain sight; each
//! tie is settled by a hash of the game's tie key (`rng::derive_seed`), the tick, the
//! site, and the keys of the unit it is broken for and of the tied units instead, so
//! it depends on those units alone.

use crate::game::Game;
use crate::hash::StateHasher;
use crate::map::mirror;
use crate::math::Vec2;
use crate::rng::{Rng, derive_seed};
use crate::types::{Team, UnitId};
use crate::unit::{Unit, UnitKind};

/// Where a tie is broken; each site draws independently of the others.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Site {
    KillCredit = 1,
    MonsterTarget,
    HealTarget,
    DashStrike,
    LineContact,
}

/// A key that orders units by what anyone who sees them observes: champions by seat,
/// then any other unit by position, kind, and team. Units with equal keys (of one kind
/// and team at one point) are ordered alike, though an observer may still tell them
/// apart, by HP for one.
pub(crate) fn observable_key(u: &Unit) -> [u32; 4] {
    let kind = match &u.kind {
        UnitKind::Champion(c) => return [0, u32::from(c.seat.0), 0, 0],
        UnitKind::Minion(m) => 0x100 | m.kind.index() as u32,
        UnitKind::Monster(m) => 0x200 | m.kind.index() as u32,
        UnitKind::Ward(w) => 0x300 | w.kind as u32,
        UnitKind::Structure(_) => 0x400,
    };
    let team = u.team.map_or(0, |t| 1 + t.index() as u32);
    [
        1,
        ordered_bits(u.pos.x),
        ordered_bits(u.pos.y),
        kind << 2 | team,
    ]
}

/// Orders points as `side` sees the map: by x, then y, on its own half, with Red's
/// view mirrored onto Blue's. A choice whose last tie-break is this key picks the
/// mirror image of the other side's choice in the mirrored game, so exact ties lean
/// toward neither side.
pub(crate) fn side_point_key(side: Team, p: Vec2) -> [u32; 2] {
    let p = match side {
        Team::Blue => p,
        Team::Red => mirror(p),
    };
    [ordered_bits(p.x), ordered_bits(p.y)]
}

/// `observable_key` as `side` sees the map, for the last tie-break of choices made for
/// one team (a nearest target, a last hit): champions by team (own first) then role,
/// any other unit by `side_point_key`, kind, and whose it is (neutral, own, other).
/// Like `observable_key` it never reads internal ids, and like `side_point_key` it
/// reads the same for mirror-image units seen from mirror-image sides.
pub(crate) fn side_key(side: Team, u: &Unit) -> [u32; 4] {
    let whose = |team: Option<Team>| match team {
        None => 0,
        Some(t) if t == side => 1,
        Some(_) => 2,
    };
    let kind = match &u.kind {
        UnitKind::Champion(c) => {
            return [0, whose(u.team), c.seat.role().index() as u32, 0];
        }
        UnitKind::Minion(m) => 0x100 | m.kind.index() as u32,
        UnitKind::Monster(m) => 0x200 | m.kind.index() as u32,
        UnitKind::Ward(w) => 0x300 | w.kind as u32,
        UnitKind::Structure(_) => 0x400,
    };
    let [x, y] = side_point_key(side, u.pos);
    [1, x, y, kind << 2 | whose(u.team)]
}

/// The bits of `x`, arranged to sort as `f32::total_cmp` does.
fn ordered_bits(x: f32) -> u32 {
    let b = x.to_bits();
    if b >> 31 == 1 { !b } else { b | 1 << 31 }
}

/// The tie key of a game with `seed`, which every tie draws from. `Game::new` derives
/// it once (`Game::tie_key`).
pub(crate) fn tie_key(seed: u64) -> u64 {
    derive_seed(seed, "moba/ties")
}

/// One of `ids`, which is not empty, chosen for `context`, the unit the tie is broken
/// for (the healer, the monster, the victim, the dasher, the line's caster): the only
/// one, or on a tie one chosen by a hash of the game's tie key, the tick, `site`, and
/// the observable keys of `context` and of the tied units, taken in key order. No
/// shared stream advances, so nothing else that happened this game (seen or not)
/// sways the choice, and neither does the order of `ids` (among units whose keys
/// differ). Ties at one site on one tick broken for different units draw apart.
pub(crate) fn pick(game: &Game, site: Site, context: UnitId, ids: &[UnitId]) -> UnitId {
    if let [only] = ids {
        return *only;
    }
    let key = |id: UnitId| observable_key(game.unit(id).expect("tied and context units exist"));
    let mut tied: Vec<([u32; 4], UnitId)> = ids.iter().map(|&id| (key(id), id)).collect();
    tied.sort_by_key(|&(k, _)| k);
    let mut h = StateHasher::new();
    h.u64(game.tie_key);
    h.u32(game.tick);
    h.u32(site as u32);
    let salt = std::iter::once(key(context)).chain(tied.iter().map(|&(k, _)| k));
    for k in salt.flatten() {
        h.u32(k);
    }
    let draw = Rng::new(h.finish()).next_u64();
    tied[(draw % tied.len() as u64) as usize].1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::GameConfig;
    use crate::testkit::*;
    use crate::types::Seat;

    const SITES: [Site; 5] = [
        Site::KillCredit,
        Site::MonsterTarget,
        Site::HealTarget,
        Site::DashStrike,
        Site::LineContact,
    ];

    #[test]
    fn pick_ignores_internal_ids_and_their_order() {
        // Four tied minions, broken for a monster, after none or three other (hidden)
        // spawns.
        let world = |hidden: usize| {
            let mut g = sandbox();
            for _ in 0..hidden {
                spawn_dummy(&mut g, Some(Team::Red), open_point(1), 100.0);
            }
            let at = |k: usize| open_point(0) + Vec2::new(60.0 * k as f32, 0.0);
            let ids: Vec<UnitId> = (0..4)
                .map(|k| spawn_dummy(&mut g, Some(Team::Red), at(k), 100.0))
                .collect();
            let context = spawn_monster(&mut g, open_point(2), 100.0);
            (g, ids, context)
        };
        let ((a, ids_a, for_a), (b, ids_b, for_b)) = (world(0), world(3));
        assert_ne!(ids_a, ids_b);
        assert_ne!(for_a, for_b);
        let reversed: Vec<UnitId> = ids_b.iter().rev().copied().collect();
        for site in SITES {
            let chosen = |g: &Game, context: UnitId, ids: &[UnitId]| {
                g.unit(pick(g, site, context, ids)).unwrap().pos
            };
            let pos_a = chosen(&a, for_a, &ids_a);
            assert_eq!(pos_a, chosen(&b, for_b, &ids_b), "{site:?}");
            assert_eq!(pos_a, chosen(&b, for_b, &reversed), "{site:?}");
        }
    }

    /// Ties broken at one site on one tick for different units draw apart: the same
    /// four tied minions, broken for each of the ten champions in turn, do not all go
    /// the same way.
    #[test]
    fn same_site_ties_on_one_tick_are_independent() {
        let mut g = sandbox();
        let at = |k: usize| open_point(0) + Vec2::new(60.0 * k as f32, 0.0);
        let ids: Vec<UnitId> = (0..4)
            .map(|k| spawn_dummy(&mut g, Some(Team::Red), at(k), 100.0))
            .collect();
        for site in SITES {
            let picks: Vec<UnitId> = Seat::ALL
                .iter()
                .map(|&s| pick(&g, site, g.champion_id(s), &ids))
                .collect();
            assert!(picks.iter().any(|&p| p != picks[0]), "{site:?}: {picks:?}");
        }
    }

    /// Mirror-image units seen from mirror-image sides read alike, and an observer's
    /// own units sort apart from the other side's.
    #[test]
    fn side_keys_read_alike_for_mirror_images() {
        let mut g = sandbox();
        let p = open_point(0);
        let red = spawn_dummy(&mut g, Some(Team::Red), p, 100.0);
        let blue = spawn_dummy(&mut g, Some(Team::Blue), mirror(p), 100.0);
        let key = |side: Team, id: UnitId| side_key(side, g.unit(id).unwrap());
        assert_eq!(key(Team::Blue, red), key(Team::Red, blue));
        assert_ne!(key(Team::Blue, red), key(Team::Red, red));
        assert_eq!(
            side_point_key(Team::Blue, p),
            side_point_key(Team::Red, mirror(p))
        );
        let champ = |side: Team, seat: u8| side_key(side, g.champion(Seat(seat)));
        assert_eq!(champ(Team::Blue, 6), champ(Team::Red, 1));
        assert_ne!(champ(Team::Blue, 6), champ(Team::Blue, 1));
    }

    #[test]
    fn tie_key_uses_the_documented_domain() {
        let g = Game::new(GameConfig::sandbox(7));
        assert_eq!(g.tie_key, derive_seed(7, "moba/ties"));
    }

    #[test]
    fn ordered_bits_sort_like_total_cmp() {
        let xs = [-1e9, -2.5, -0.0, 0.0, 1e-30, 1.0, 7500.25, 1e9];
        for w in xs.windows(2) {
            assert!(ordered_bits(w[0]) < ordered_bits(w[1]), "{w:?}");
        }
    }
}
