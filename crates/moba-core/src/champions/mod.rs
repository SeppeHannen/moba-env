pub mod gravel;
pub mod mender;
pub mod quill;
pub mod thorn;
pub mod vesper;

use crate::abilities::{self, AbilityDef, AbilityEffect, PendingCast};
use crate::effects;
use crate::game::Game;
use crate::math::Vec2;
use crate::stats::Stats;
use crate::types::{Role, Slot, Team};
use crate::unit::Unit;
use std::sync::Arc;

/// The five champions; v1 is a mirror match with one champion per role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChampionKind {
    Gravel,
    Thorn,
    Vesper,
    Quill,
    Mender,
}

impl ChampionKind {
    pub const ALL: [ChampionKind; 5] = [
        ChampionKind::Gravel,
        ChampionKind::Thorn,
        ChampionKind::Vesper,
        ChampionKind::Quill,
        ChampionKind::Mender,
    ];

    pub fn for_role(role: Role) -> ChampionKind {
        match role {
            Role::Top => ChampionKind::Gravel,
            Role::Jungle => ChampionKind::Thorn,
            Role::Mid => ChampionKind::Vesper,
            Role::Bot => ChampionKind::Quill,
            Role::Support => ChampionKind::Mender,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// The ability each skill point of `kind` goes to, from level 1 to 18. Fixed data,
/// not balance: bots level by it, and a harness may auto-level by it (spec section 7.2).
pub fn default_level_order(kind: ChampionKind) -> [Slot; 18] {
    use Slot::{E, Q, R, W};
    // The basic abilities in the order they are maxed.
    let (a, b, c) = match kind {
        ChampionKind::Gravel => (Q, E, W),
        ChampionKind::Thorn => (W, Q, E),
        ChampionKind::Vesper | ChampionKind::Quill => (Q, W, E),
        ChampionKind::Mender => (W, E, Q),
    };
    [a, b, c, a, a, R, a, b, a, b, R, b, b, c, c, R, c, c]
}

/// A champion's tunable definition, stored in `Balance::champions`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChampionDef {
    /// Level 1 stats.
    pub base: Stats,
    /// Added per level after the first.
    pub growth: Stats,
    /// Ranged basic attacks launch a homing projectile; melee ones land at the end of the windup.
    pub ranged: bool,
    pub projectile_speed: f32,
    /// Fraction of the attack period spent winding up.
    pub windup_frac: f32,
    /// Indexed by `Slot::index()`.
    pub abilities: [AbilityDef; 4],
}

impl ChampionDef {
    /// Stats at `level`: base plus growth for every level after the first.
    pub fn stats_at(&self, level: u8) -> Stats {
        self.base + self.growth.scaled(f32::from(level.saturating_sub(1)))
    }
}

/// Start of a tick: resolve due casts and summoner spells, from casters that can still act, in two steps. First every cast works out
/// its effects from the same state, reading the game and changing nothing; then all
/// the effects apply (see `effects`). No cast sees what another did, so neither
/// issue order nor unit id order favors a side, and a caster that teleports is still
/// where it started for every cast of that tick, its own other casts included.
/// Every caster's recall ends, whether it was started before or after the cast.
pub(crate) fn resolve_casts(game: &mut Game) {
    let balance = Arc::clone(&game.config.balance);
    let casters = (game.casts.iter().map(|c| c.caster))
        .chain(game.summoners.iter().map(|s| s.caster))
        .collect::<Vec<_>>();
    for id in casters {
        if let Some(c) = game.unit_mut(id).and_then(Unit::champion_mut) {
            c.recall_done_at = None;
        }
    }
    let mut planned = Vec::new();
    for cast in std::mem::take(&mut game.casts) {
        let Some(champ) = game
            .unit(cast.caster)
            .filter(|u| u.can_act())
            .and_then(Unit::champion)
            .map(|c| c.champ)
        else {
            continue;
        };
        let def = &balance.champion(champ).abilities[cast.slot.index()];
        // Delayed casts commit their aim and cost on press. Death or disabling control
        // interrupts the preparation. Movement orders wait for the release boundary.
        if game.config.player_controls && def.effect.cast_ticks() > 0 {
            if game
                .unit(cast.caster)
                .is_some_and(|u| abilities::stunned_during(u, game.tick))
            {
                continue;
            }
            if game.tick < cast.release_at {
                game.casts.push(cast);
                continue;
            }
        }
        game.signal(cast.caster, cast.target, def.name);
        let out = &mut planned;
        match &def.effect {
            AbilityEffect::ShatterStrike(p) => gravel::shatter_strike(game, &cast, p, out),
            AbilityEffect::StoneSkin(p) => gravel::stone_skin(game, &cast, p, out),
            AbilityEffect::Charge(p) => gravel::charge(game, &cast, p, out),
            AbilityEffect::Landslide(p) => gravel::landslide(game, &cast, p, out),
            AbilityEffect::Lunge(p) => thorn::lunge(game, &cast, p, out),
            AbilityEffect::Bramble(p) => thorn::bramble(game, &cast, p, out),
            AbilityEffect::Hamstring(p) => thorn::hamstring(game, &cast, p, out),
            AbilityEffect::Hunt(p) => thorn::hunt(game, &cast, p, out),
            AbilityEffect::ArcBolt(p) => vesper::arc_bolt(game, &cast, def, p, out),
            AbilityEffect::GravityWell(p) => vesper::gravity_well(game, &cast, p, out),
            AbilityEffect::Blink => vesper::blink(game, &cast, out),
            AbilityEffect::Starfall(p) => vesper::starfall(game, &cast, p, out),
            AbilityEffect::Volley(p) => quill::volley(game, &cast, def, p, out),
            AbilityEffect::Focus(p) => quill::focus(game, &cast, p, out),
            AbilityEffect::Tumble(p) => quill::tumble(game, &cast, def, p, out),
            AbilityEffect::Longshot(p) => quill::longshot(game, &cast, def, p, out),
            AbilityEffect::Bind(p) => mender::bind(game, &cast, def, p, out),
            AbilityEffect::Mend(p) => mender::mend(game, &cast, p, out),
            AbilityEffect::Bulwark(p) => mender::bulwark(game, &cast, p, out),
            AbilityEffect::Sanctuary(p) => mender::sanctuary(game, &cast, p, out),
        }
    }
    // In caster order, so issue order never shows in how the spells' effects apply;
    // Heal's exact ties go to `ties::pick`, which no order sways.
    let mut spells = std::mem::take(&mut game.summoners);
    spells.sort_by_key(|s| s.caster);
    for spell in spells {
        if game.unit(spell.caster).is_some_and(Unit::can_act) {
            game.signal_summoner(spell.caster, spell.target, spell.spell);
            abilities::plan_summoner(game, &spell, &mut planned);
        }
    }
    effects::apply_effects(game, planned);
}

/// The caster, its team, and where a resolving cast is aimed (see
/// `abilities::cast_point`).
pub(crate) fn caster_and_point<'a>(
    game: &'a Game,
    cast: &PendingCast,
) -> Option<(&'a Unit, Team, Vec2)> {
    let u = game.unit(cast.caster)?;
    Some((u, u.team?, abilities::cast_point(game, cast.target)?))
}

/// The caster, its team, and the unit vector from the caster toward where a
/// resolving cast is aimed; `None` when that point is the caster's own position.
pub(crate) fn caster_and_direction<'a>(
    game: &'a Game,
    cast: &PendingCast,
) -> Option<(&'a Unit, Team, Vec2)> {
    let (u, team, aim) = caster_and_point(game, cast)?;
    let dir = (aim - u.pos).normalized();
    (dir != Vec2::ZERO).then_some((u, team, dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Dash, DashDest, start_dash};
    use crate::map::mirror;
    use crate::orders::{Action, CastTarget, Command, Reject};
    use crate::testkit::*;
    use crate::types::{Seat, Slot, Tick, secs};
    use crate::unit::StatusKind;

    #[test]
    fn roster_by_role_and_index() {
        let kinds = Role::ALL.map(ChampionKind::for_role);
        assert_eq!(kinds, ChampionKind::ALL);
        for (i, k) in ChampionKind::ALL.iter().enumerate() {
            assert_eq!(k.index(), i);
        }
    }

    #[test]
    fn default_level_orders_are_legal() {
        for kind in ChampionKind::ALL {
            let order = default_level_order(kind);
            let mut ranks = [0u8; 4];
            for (i, slot) in order.iter().enumerate() {
                let level = i as u8 + 1;
                ranks[slot.index()] += 1;
                assert!(
                    ranks[slot.index()] <= abilities::max_rank(*slot, level),
                    "{kind:?} level {level}: {slot:?} rank {}",
                    ranks[slot.index()]
                );
            }
            assert_eq!(ranks, [5, 5, 5, 3], "{kind:?} maxes every ability");
            // Every basic ability is learned by level 3, so a level 6 duel uses all four.
            let mut first_three = order[..3].to_vec();
            first_three.sort();
            assert_eq!(first_three, [Slot::Q, Slot::W, Slot::E], "{kind:?}");
        }
    }

    #[test]
    fn dash_into_wall_stops_at_wall() {
        // West of a wall block in Blue's west jungle that spans x 2450 to 3150.
        let start = Vec2::new(2250.0, 5800.0);
        let into_wall = start + Vec2::new(450.0, 0.0);
        // Gravel's Charge and Quill's Tumble.
        for seat in [Seat(0), Seat(3)] {
            let mut g = sandbox();
            let grid = &g.map.grid;
            assert!(grid.is_walkable(start) && !grid.is_walkable(start + Vec2::new(300.0, 0.0)));
            place(&mut g, seat, start);
            learn_all(&mut g, seat);
            issue_cast(&mut g, seat, Slot::E, CastTarget::Point(into_wall)).unwrap();
            let id = g.champion_id(seat);
            finish_dash(&mut g, id);
            let at = g.champion(seat).pos;
            assert!(g.map.grid.is_walkable(at), "{seat:?} {at:?}");
            assert!(
                at.y == start.y && at.x > 2400.0 && at.x < 2450.0,
                "{seat:?} {at:?}"
            );
        }
    }

    #[test]
    fn dash_to_own_position_is_noop() {
        // Every directional ability, dashes and skillshots alike, aimed at the
        // caster's own position is refused at no cost.
        let p = open_point(0);
        let mut refused = Vec::new();
        for seat in [0, 1, 2, 3, 4].map(Seat) {
            let mut g = sandbox();
            place(&mut g, seat, p);
            learn_all(&mut g, seat);
            let mana = g.champion(seat).mana;
            let kind = g.champion_state(seat).champ;
            for slot in [Slot::Q, Slot::W, Slot::E, Slot::R] {
                let def = g.balance().champion(kind).abilities[slot.index()].clone();
                if def.effect.directional() {
                    let r = issue_cast(&mut g, seat, slot, CastTarget::Point(p));
                    assert_eq!(r, Err(Reject::InvalidPoint), "{}", def.name);
                    refused.push(def.name);
                }
            }
            assert_eq!(g.champion(seat).mana, mana);
            assert_eq!(g.champion_state(seat).ready_at, [0; 4]);
            run_secs(&mut g, 0.5);
            assert_eq!(g.champion(seat).pos, p);
            assert!(g.projectiles.is_empty() && g.zones.is_empty());
        }
        let expected = ["Charge", "Arc Bolt", "Volley", "Tumble", "Longshot", "Bind"];
        assert_eq!(refused, expected);

        // A dash to where its unit stands ends on its first tick without moving it.
        let mut g = sandbox();
        place(&mut g, Seat(0), p);
        let id = g.champion_id(Seat(0));
        let dash = Dash {
            dest: DashDest::Point {
                to: p,
                stop_at: None,
            },
            speed: 1200.0,
            strike: None,
        };
        start_dash(&mut g, id, dash);
        g.tick();
        let u = g.champion(Seat(0));
        assert!(u.dash.is_none());
        assert_eq!(u.pos, p);
    }

    /// One escape: Vesper's Blink or Flash.
    fn escape(flash: bool, to: Vec2) -> Command {
        if flash {
            Command::Act(Action::Flash(to))
        } else {
            let target = CastTarget::Point(to);
            Command::Act(Action::Cast {
                slot: Slot::E,
                target,
            })
        }
    }

    #[test]
    fn lunge_at_an_escaping_vesper_agrees_in_both_issue_orders_and_mirrored() {
        // Thorn Lunges at the enemy Vesper as she Blinks or Flashes away in the same
        // tick: the Lunge follows her to where she lands, whoever issued first and
        // whichever side is which.
        let p = open_point(0);
        let mut outcomes = Vec::new();
        for flash in [false, true] {
            for blue_thorn in [true, false] {
                for thorn_first in [true, false] {
                    let (thorn, vesper) = if blue_thorn {
                        (Seat(1), Seat(7))
                    } else {
                        (Seat(6), Seat(2))
                    };
                    let side: fn(Vec2) -> Vec2 = if blue_thorn { |v| v } else { mirror };
                    let mut g = sandbox();
                    for (seat, at) in [(thorn, p), (vesper, p + Vec2::new(300.0, 0.0))] {
                        place(&mut g, seat, side(at));
                        learn_all(&mut g, seat);
                    }
                    let landing = side(p + Vec2::new(300.0, 300.0));
                    let target = CastTarget::Unit(g.champion_id(vesper));
                    let lunge = Command::Act(Action::Cast {
                        slot: Slot::Q,
                        target,
                    });
                    let mut order = vec![(thorn, lunge), (vesper, escape(flash, landing))];
                    if !thorn_first {
                        order.reverse();
                    }
                    for (seat, cmd) in order {
                        g.issue(seat, cmd).unwrap();
                    }
                    let id = g.champion_id(thorn);
                    let contact = finish_dash(&mut g, id);
                    let (t, v) = (g.champion(thorn), g.champion(vesper));
                    let case = format!(
                        "flash {flash}, blue thorn {blue_thorn}, thorn first {thorn_first}"
                    );
                    assert_eq!(v.pos, landing, "{case}");
                    assert_close(t.pos.distance(landing), t.radius + v.radius);
                    assert!(v.hp < v.stats.max_hp, "{case}");
                    outcomes.push((case, contact, v.stats.max_hp - v.hp, side(t.pos)));
                }
            }
        }
        let (_, contact, damage, at) = outcomes[0].clone();
        for (case, c, d, a) in &outcomes {
            assert_eq!((*c, *d), (contact, damage), "{case}");
            assert!(a.distance(at) < 1e-2, "{case}: {a:?} vs {at:?}");
        }
    }

    #[test]
    fn stone_skin_and_bulwark_drain_soonest_expiring_first_in_both_orders() {
        let p = open_point(0);
        let mut results = Vec::new();
        for gravel_first in [true, false] {
            let mut g = sandbox();
            place(&mut g, Seat(0), p);
            place(&mut g, Seat(4), p + Vec2::new(300.0, 0.0));
            learn_all(&mut g, Seat(0));
            learn_all(&mut g, Seat(4));
            let gravel = g.champion_id(Seat(0));
            let skin = (Seat(0), Slot::W, CastTarget::None);
            let bulwark = (Seat(4), Slot::E, CastTarget::Unit(gravel));
            let order = if gravel_first {
                [skin, bulwark]
            } else {
                [bulwark, skin]
            };
            for (seat, slot, target) in order {
                issue_cast(&mut g, seat, slot, target).unwrap();
            }
            let cast_at = g.tick;
            g.tick();
            let shields = |g: &Game| -> Vec<(Tick, f32)> {
                let mut v: Vec<_> = g
                    .champion(Seat(0))
                    .statuses
                    .iter()
                    .filter_map(|s| match s.kind {
                        StatusKind::Shield(a) => Some((s.expires_at, a)),
                        _ => None,
                    })
                    .collect();
                v.sort_by_key(|&(at, _)| at);
                v
            };
            let full = shields(&g);
            // Bulwark ends first, so it absorbs first.
            assert_eq!(
                g.apply_damage(gravel, 50.0, crate::stats::DamageType::True, None),
                0.0
            );
            let hit = shields(&g);
            g.advance(secs(2.5));
            results.push((cast_at, full, hit, shields(&g)));
        }
        assert_eq!(results[0], results[1]);
        let (cast_at, full, hit, later) = &results[0];
        let (bulwark_ends, skin_ends) = (cast_at + secs(2.5), cast_at + secs(3.0));
        assert_eq!(
            full.iter().map(|s| s.0).collect::<Vec<_>>(),
            [bulwark_ends, skin_ends]
        );
        assert_eq!(hit, &vec![(bulwark_ends, full[0].1 - 50.0), full[1]]);
        assert_eq!(later, &vec![full[1]]);
    }
}
