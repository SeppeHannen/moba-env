//! Fog of war (spec section 6.12): what each team sees, bushes, and wards.

use crate::balance::VisionBalance;
use crate::game::Game;
use crate::hash::StateHasher;
use crate::items::{self, ItemId};
use crate::map::{BushId, NavGrid, StructureKind};
use crate::math::Vec2;
use crate::orders::{Reject, WardKind};
use crate::state_hash::Fingerprint;
use crate::stats::Stats;
use crate::ties;
use crate::types::{Seat, Team, Tick, UnitId, secs};
use crate::unit::{StatusKind, Unit, UnitKind, WardState};
use std::sync::Arc;

/// Whether `team` sees unit `id` as of the last vision phase.
pub fn is_visible(game: &Game, team: Team, id: UnitId) -> bool {
    game.unit(id).is_some_and(|u| u.visible_to[team.index()])
}

/// Unit `id` if `team` sees it. A unit the team cannot see answers `NotVisible`
/// whether it lives, died, was removed or never existed, so a rejected order or cast
/// tells a team nothing its vision does not.
pub(crate) fn visible_unit(game: &Game, team: Team, id: UnitId) -> Result<&Unit, Reject> {
    game.unit(id)
        .filter(|u| u.visible_to[team.index()])
        .ok_or(Reject::NotVisible)
}

/// What a team sees at once, before any vision phase has run: its own units, and
/// every structure.
pub(crate) fn initial_visibility(team: Option<Team>, kind: &UnitKind) -> [bool; 2] {
    Team::ALL.map(|t| team == Some(t) || matches!(kind, UnitKind::Structure(_)))
}

/// A unit giving its team vision, as the vision phase found it.
#[derive(Clone, Debug)]
pub(crate) struct Source {
    pos: Vec2,
    /// Sight radius plus the source's own radius.
    reach: f32,
    bush: Option<BushId>,
    /// Only sentry wards see stealth wards.
    sentry: bool,
}

impl Fingerprint for Source {
    fn fingerprint(&self, h: &mut StateHasher) {
        let Source {
            pos,
            reach,
            bush,
            sentry,
        } = self;
        pos.fingerprint(h);
        reach.fingerprint(h);
        bush.fingerprint(h);
        sentry.fingerprint(h);
    }
}

/// Whether `u` is still on the map once tick `tick` is over: alive, and not a ward
/// whose lifetime ends with this tick. The cleanup phase drops wards by this rule, and
/// the vision phase before it counts only these units, so no unit gives vision on the
/// tick it goes, and a team never first sees a unit that is gone before the team can
/// observe it (a sighting it never observed would shift its later observed ids).
fn outlasts(u: &Unit, tick: Tick) -> bool {
    u.alive && !matches!(&u.kind, UnitKind::Ward(w) if w.expires_at.is_some_and(|t| t <= tick + 1))
}

/// How far `u` sees, if it gives its team vision: living champions, minions, towers,
/// and wards do; monsters, barracks, and cores do not.
fn sight(b: &VisionBalance, u: &Unit) -> Option<f32> {
    if !u.alive || u.team.is_none() {
        return None;
    }
    match &u.kind {
        UnitKind::Champion(_) => Some(b.champion_sight),
        UnitKind::Minion(_) => Some(b.minion_sight),
        UnitKind::Structure(s) => matches!(
            s.kind,
            StructureKind::Tower { .. } | StructureKind::CoreTower { .. }
        )
        .then_some(b.tower_sight),
        UnitKind::Ward(w) => Some(match w.kind {
            WardKind::Stealth => b.stealth_ward_sight,
            WardKind::Sentry => b.sentry_ward_sight,
        }),
        UnitKind::Monster(_) => None,
    }
}

/// The vision sources among `team`'s units that outlast this tick, where they stand now.
fn sources(game: &Game, team: Team) -> Vec<Source> {
    let (b, grid) = (&game.config.balance.vision, &game.map.grid);
    let source = |u: &Unit| {
        Some(Source {
            pos: u.pos,
            reach: sight(b, u)? + u.radius,
            bush: grid.bush_at(u.pos),
            sentry: matches!(&u.kind, UnitKind::Ward(w) if w.kind == WardKind::Sentry),
        })
    };
    let own = |u: &&Unit| u.team == Some(team) && outlasts(u, game.tick);
    game.units.iter().filter(own).filter_map(source).collect()
}

/// Whether source `s` sees something of `radius` at `pos`, standing in `bush`: within
/// the sight radius edge to edge, allowed by the bush rule, with a clear line between
/// their centres. The cheap tests come first.
fn reaches(grid: &NavGrid, s: &Source, pos: Vec2, radius: f32, bush: Option<BushId>) -> bool {
    let reach = s.reach + radius;
    s.pos.distance_sq(pos) <= reach * reach
        && bush.is_none_or(|b| s.bush == Some(b))
        && grid.line_of_sight(s.pos, pos)
}

/// Whether `team` sees the point `p`, by the rule for a unit of no size standing there
/// (bushes and walls included). Like `Unit::visible_to`, it is as of the last vision
/// phase, so it never runs ahead of what the team's observations show.
pub fn sees_point(game: &Game, team: Team, p: Vec2) -> bool {
    let grid = &game.map.grid;
    let bush = grid.bush_at(p);
    game.vision_sources[team.index()]
        .iter()
        .any(|s| reaches(grid, s, p, 0.0, bush))
}

/// Require the last published identity and sight of the current position. This
/// also protects transient events after movement but before the next vision phase.
pub(crate) fn sees_actor(game: &Game, team: Team, u: &Unit) -> bool {
    u.visible_to[team.index()]
        && (u.team == Some(team) || seen_by(&game.map.grid, &game.vision_sources[team.index()], u))
}

/// Vision phase: sets every unit's `visible_to`. A team always sees its own units
/// and every structure, alive or not. It sees another unit that outlasts this tick
/// (`outlasts`) and is revealed (`StatusKind::Revealed`) or within the sight radius
/// (edge to edge) of one of its sources with a clear line between their centres,
/// where a unit in a bush is seen only from inside the same bush and a stealth ward
/// only by sentry wards. Every unit is judged from the same state, so unit order
/// cannot matter. It also notes which units each team saw go this tick (see
/// `Game::seen_going`).
pub(crate) fn vision_phase(game: &mut Game) {
    let (grid, now) = (&game.map.grid, game.tick);
    let sources = Team::ALL.map(|team| sources(game, team));
    // A unit of another team that the team saw as the tick began and that goes with
    // it, judged where it went by the rule for one that stays.
    game.seen_going = Team::ALL.map(|team| {
        let t = team.index();
        game.units
            .iter()
            .filter(|u| {
                u.visible_to[t]
                    && u.team != Some(team)
                    && !matches!(u.kind, UnitKind::Structure(_))
                    && !outlasts(u, now)
                    && seen_by(grid, &sources[t], u)
            })
            .map(|u| u.id)
            .collect()
    });
    let seen: Vec<[bool; 2]> = game
        .units
        .iter()
        .map(|u| {
            if matches!(u.kind, UnitKind::Structure(_)) {
                return [true; 2];
            }
            Team::ALL.map(|team| {
                u.team == Some(team)
                    || (outlasts(u, now) && seen_by(grid, &sources[team.index()], u))
            })
        })
        .collect();
    let mut first_seen: [Vec<([u32; 4], UnitId)>; 2] = Default::default();
    for (u, v) in game.units.iter_mut().zip(seen) {
        for team in Team::ALL {
            let t = team.index();
            if v[t] && !u.visible_to[t] {
                first_seen[t].push((ties::observable_key(u), u.id));
            }
        }
        u.visible_to = v;
    }
    // Units a team starts seeing together are numbered in the order of what it sees
    // of them, not by internal id (see `obs_id`).
    for (sightings, mut ids) in game.sightings.iter_mut().zip(first_seen) {
        ids.sort_by_key(|&(key, _)| key);
        for (_, id) in ids {
            sightings.note(id);
        }
    }
    game.vision_sources = sources;
}

/// Whether a team with `sources` sees `u`, a unit of another team or none, where it
/// stands. It does not ask whether `u` outlasts this tick: the vision phase applies
/// it both to units that do and, for `Game::seen_going`, to units that go with it.
fn seen_by(grid: &NavGrid, sources: &[Source], u: &Unit) -> bool {
    if u.statuses.iter().any(|s| s.kind == StatusKind::Revealed) {
        return true;
    }
    let stealth = matches!(&u.kind, UnitKind::Ward(w) if w.kind == WardKind::Stealth);
    let bush = grid.bush_at(u.pos);
    sources
        .iter()
        .any(|s| (s.sentry || !stealth) && reaches(grid, s, u.pos, u.radius, bush))
}

/// Places a ward for `seat` at `pos`: a stealth ward uses one of the champion's
/// charges, a sentry ward one Sentry Ward from its inventory. Checks in order:
/// `Dead`; `NoCharges` for a stealth ward with no charge left, `NotOwned` for a
/// sentry ward with none held; `InvalidPoint` for a point that is not finite;
/// `OutOfRange` beyond the place range from the champion's centre (the rule for
/// point casts); `InvalidPoint` for a point that is not walkable. A rejected
/// placement costs nothing. When the champion already has the most wards of the
/// kind allowed on the map, its oldest of that kind is removed, and the enemy team
/// sees it go (`Game::seen_going`) if its vision held it, as for a ward that dies.
pub(crate) fn place_ward(
    game: &mut Game,
    seat: Seat,
    pos: Vec2,
    kind: WardKind,
) -> Result<(), Reject> {
    let balance = Arc::clone(&game.config.balance);
    let b = &balance.vision;
    let me = game.champion(seat);
    if !me.alive {
        return Err(Reject::Dead);
    }
    let c = me.champion().expect("champion units hold champion state");
    let sentry_slot = match kind {
        WardKind::Stealth if c.ward_charges == 0 => return Err(Reject::NoCharges),
        WardKind::Stealth => None,
        WardKind::Sentry => Some(items::slot_of(c, ItemId::SentryWard).ok_or(Reject::NotOwned)?),
    };
    if !(pos.x.is_finite() && pos.y.is_finite()) {
        return Err(Reject::InvalidPoint);
    }
    if me.pos.distance(pos) > b.ward_place_range {
        return Err(Reject::OutOfRange);
    }
    if !game.map.grid.is_walkable(pos) {
        return Err(Reject::InvalidPoint);
    }
    let (id, now) = (me.id, game.tick);
    let c = game
        .unit_mut(id)
        .and_then(Unit::champion_mut)
        .expect("champion state");
    match sentry_slot {
        Some(index) => items::take_one(c, index),
        None => {
            // The recharge clock runs while the champion is below its charges.
            if c.ward_charges >= b.ward_charges {
                c.ward_recharge_at = now + secs(b.ward_recharge_secs);
            }
            c.ward_charges -= 1;
        }
    }
    let limit = usize::from(match kind {
        WardKind::Stealth => b.max_stealth_wards,
        WardKind::Sentry => b.max_sentry_wards,
    });
    let mine: Vec<UnitId> = game
        .units
        .iter()
        .filter(|u| matches!(&u.kind, UnitKind::Ward(w) if w.owner == seat && w.kind == kind))
        .map(|u| u.id)
        .collect();
    // Ids grow with placement, so the first are the oldest.
    let excess = (mine.len() + 1).saturating_sub(limit).min(mine.len());
    let removed = &mine[..excess];
    // Each enemy team whose vision holds a removed ward sees it go, as if it died.
    for &id in removed {
        let seen = game.unit(id).expect("the champion's ward").visible_to;
        let enemy = seat.team().other();
        let going = &mut game.seen_going[enemy.index()];
        if seen[enemy.index()]
            && let Err(at) = going.binary_search(&id)
        {
            going.insert(at, id);
        }
    }
    game.units.retain(|u| !removed.contains(&u.id));
    add_ward(game, seat, kind, pos);
    Ok(())
}

/// Adds a ward of `seat`'s at `pos`, without the checks of `place_ward`. A stealth
/// ward expires after its lifetime; a sentry ward lasts until killed.
pub(crate) fn add_ward(game: &mut Game, seat: Seat, kind: WardKind, pos: Vec2) -> UnitId {
    let b = Arc::clone(&game.config.balance);
    let expires_at = match kind {
        WardKind::Stealth => Some(game.tick + secs(b.vision.stealth_ward_secs)),
        WardKind::Sentry => None,
    };
    let state = WardState {
        kind,
        owner: seat,
        expires_at,
    };
    let base = Stats {
        max_hp: b.vision.ward_hp,
        ..Stats::default()
    };
    game.spawn_unit(
        Some(seat.team()),
        UnitKind::Ward(state),
        pos,
        b.combat.ward_radius,
        base,
    )
}

/// Spawn phase: a champion below its stealth ward charges gets one back on the tick
/// that completes its recharge time, dead or alive; the next is due a full recharge
/// time after that.
pub(crate) fn recharge_wards(game: &mut Game) {
    let balance = Arc::clone(&game.config.balance);
    let b = &balance.vision;
    let now = game.tick;
    for u in &mut game.units {
        if let Some(c) = u.champion_mut()
            && c.ward_charges < b.ward_charges
            && now + 1 >= c.ward_recharge_at
        {
            c.ward_charges += 1;
            c.ward_recharge_at += secs(b.ward_recharge_secs);
        }
    }
}

/// A champion basic attack reaching a ward removes one HP, whatever its damage;
/// nothing else harms a ward. (Abilities, Smite, minions, towers, and monsters
/// never target or touch wards, so a champion's hit on a ward is a basic attack.)
pub(crate) fn hit_ward(game: &mut Game, ward: UnitId, source: UnitId) {
    if game.unit(source).is_none_or(|s| s.champion().is_none()) {
        return;
    }
    let Some(w) = game.unit_mut(ward).filter(|w| w.alive && w.hp > 0.0) else {
        return;
    };
    w.hp = (w.hp - 1.0).max(0.0);
    if w.hp <= 0.0 {
        game.record_killing_blow(ward, Some(source));
    }
}

/// Cleanup phase: drops dead wards, and stealth wards whose lifetime ends with this
/// tick: every ward that does not outlast it (`outlasts`).
pub(crate) fn cleanup_phase(game: &mut Game) {
    let now = game.tick;
    game.units
        .retain(|u| !matches!(u.kind, UnitKind::Ward(_)) || outlasts(u, now));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::balance::Balance;
    use crate::combat::{OnHit, Projectile, ProjectileKind};
    use crate::effects::{Area, LineHits, Zone, ZoneEffect};
    use crate::game::GameConfig;
    use crate::items::ItemSlot;
    use crate::map::{TowerTier, mirror};
    use crate::minions::spawn_lane_minion;
    use crate::orders::{Action, CastTarget, Command, StandingOrder};
    use crate::stats::DamageType;
    use crate::testkit::*;
    use crate::types::{Lane, Role, Slot};
    use crate::unit::MinionKind;

    /// Blue and Red Gravel.
    const BLUE: Seat = Seat(0);
    const RED: Seat = Seat(5);

    /// A stretch of Blue's bot lane with a clear sight line along y = 800 between
    /// `lane(0)` and `lane(1250)`, far from every Red structure.
    fn lane(dx: f32) -> Vec2 {
        Vec2::new(6200.0 + dx, 800.0)
    }

    /// Walkable points on either side of the central wall block in Blue's west
    /// jungle, 950 apart with the block between them.
    const WEST_OF_BLOCK: Vec2 = Vec2 {
        x: 2350.0,
        y: 5800.0,
    };
    const EAST_OF_BLOCK: Vec2 = Vec2 {
        x: 3300.0,
        y: 5800.0,
    };

    /// Two points inside the bush at the west jungle's lane entrance, a point outside
    /// it with a clear line into it, and a point in the next bush along the river
    /// entrance.
    const IN_BUSH: Vec2 = Vec2 {
        x: 2150.0,
        y: 6500.0,
    };
    const IN_BUSH_2: Vec2 = Vec2 {
        x: 2300.0,
        y: 6600.0,
    };
    const OUTSIDE_BUSH: Vec2 = Vec2 {
        x: 2200.0,
        y: 6100.0,
    };
    const OTHER_BUSH: Vec2 = Vec2 {
        x: 3075.0,
        y: 6750.0,
    };

    /// Walkable points on either side of the same wall block, 850 apart.
    const BLOCK_WEST_EDGE: Vec2 = Vec2 {
        x: 2400.0,
        y: 5800.0,
    };
    const BLOCK_EAST_EDGE: Vec2 = Vec2 {
        x: 3250.0,
        y: 5800.0,
    };

    /// Sends a champion back to its fountain, out of everyone's way.
    fn home(g: &mut Game, seat: Seat) {
        let fountain = g.map.fountains[seat.team().index()];
        place(g, seat, fountain);
    }

    fn sees(g: &Game, viewer: Seat, target: Seat) -> bool {
        is_visible(g, viewer.team(), g.champion_id(target))
    }

    fn ward(g: &mut Game, seat: Seat, pos: Vec2, kind: WardKind) -> Result<(), Reject> {
        g.issue(seat, Command::Act(Action::PlaceWard { pos, kind }))
    }

    /// `seat`'s wards of `kind` on the map, oldest first.
    fn wards_of(g: &Game, seat: Seat, kind: WardKind) -> Vec<UnitId> {
        g.units
            .iter()
            .filter(|u| matches!(&u.kind, UnitKind::Ward(w) if w.owner == seat && w.kind == kind))
            .map(|u| u.id)
            .collect()
    }

    fn give_sentries(g: &mut Game, seat: Seat, count: u8) {
        let id = g.champion_id(seat);
        g.unit_mut(id).unwrap().champion_mut().unwrap().items[0] = Some(ItemSlot {
            id: ItemId::SentryWard,
            count,
        });
    }

    fn charges(g: &Game, seat: Seat) -> u8 {
        g.champion_state(seat).ward_charges
    }

    fn attack(g: &mut Game, seat: Seat, target: UnitId) -> Result<(), Reject> {
        let order = StandingOrder::AttackUnit {
            target,
            cast: vec![],
        };
        g.issue(seat, Command::Order(order))
    }

    fn vb() -> VisionBalance {
        Balance::default().vision
    }

    #[test]
    fn enemy_in_range_with_los_visible() {
        let mut g = sandbox();
        assert!(g.map.grid.line_of_sight(lane(0.0), lane(1250.0)));
        let b = vb();
        let champ = g.balance().combat.champion_radius;
        let ward_r = g.balance().combat.ward_radius;
        let minion_r = g.balance().combat.minion_radius;
        // Red's champion sees Blue's 1,100 edge to edge.
        place(&mut g, RED, lane(0.0));
        let reach = b.champion_sight + 2.0 * champ;
        place(&mut g, BLUE, lane(reach - 10.0));
        assert!(sees(&g, RED, BLUE));
        place(&mut g, BLUE, lane(reach + 10.0));
        assert!(!sees(&g, RED, BLUE));

        // A minion sees 800, a ward 900.
        home(&mut g, RED);
        let m = spawn_minion(
            &mut g,
            Some(Team::Red),
            crate::unit::MinionKind::Melee,
            lane(0.0),
            100.0,
        );
        let reach = b.minion_sight + minion_r + champ;
        place(&mut g, BLUE, lane(reach - 10.0));
        assert!(sees(&g, RED, BLUE));
        place(&mut g, BLUE, lane(reach + 10.0));
        assert!(!sees(&g, RED, BLUE));
        let far = g.map.fountains[1];
        g.unit_mut(m).unwrap().pos = far;
        for (kind, sight) in [
            (WardKind::Stealth, b.stealth_ward_sight),
            (WardKind::Sentry, b.sentry_ward_sight),
        ] {
            let w = spawn_ward(&mut g, RED, kind, lane(0.0));
            let reach = sight + ward_r + champ;
            place(&mut g, BLUE, lane(reach - 10.0));
            assert!(sees(&g, RED, BLUE), "{kind:?}");
            place(&mut g, BLUE, lane(reach + 10.0));
            assert!(!sees(&g, RED, BLUE), "{kind:?}");
            g.units.retain(|u| u.id != w);
        }
    }

    #[test]
    fn wall_blocks_vision() {
        let mut g = sandbox();
        let grid = &g.map.grid;
        assert!(grid.is_walkable(WEST_OF_BLOCK) && grid.is_walkable(EAST_OF_BLOCK));
        assert!(!grid.line_of_sight(WEST_OF_BLOCK, EAST_OF_BLOCK));
        assert!(WEST_OF_BLOCK.distance(EAST_OF_BLOCK) < vb().champion_sight);
        place(&mut g, BLUE, WEST_OF_BLOCK);
        place(&mut g, RED, EAST_OF_BLOCK);
        g.tick();
        assert!(!sees(&g, BLUE, RED) && !sees(&g, RED, BLUE));
        // North of the champion, clear of the block, the line is clear.
        let clear = Vec2::new(2350.0, 6300.0);
        assert!(g.map.grid.line_of_sight(WEST_OF_BLOCK, clear));
        place(&mut g, RED, clear);
        g.tick();
        assert!(sees(&g, BLUE, RED) && sees(&g, RED, BLUE));
    }

    #[test]
    fn bush_hides_unless_viewer_in_same_bush() {
        let mut g = sandbox();
        let grid = &g.map.grid;
        let bush = grid.bush_at(IN_BUSH).expect("in a bush");
        assert_eq!(grid.bush_at(IN_BUSH_2), Some(bush));
        assert_eq!(grid.bush_at(OUTSIDE_BUSH), None);
        let other = grid.bush_at(OTHER_BUSH).expect("in a bush");
        assert_ne!(other, bush);
        for p in [OUTSIDE_BUSH, IN_BUSH_2, OTHER_BUSH] {
            assert!(grid.line_of_sight(p, IN_BUSH), "{p:?}");
        }
        place(&mut g, RED, IN_BUSH);
        place(&mut g, BLUE, OUTSIDE_BUSH);
        assert!(!sees(&g, BLUE, RED), "hidden from outside");
        assert!(sees(&g, RED, BLUE), "a unit in a bush sees out");
        place(&mut g, BLUE, OTHER_BUSH);
        assert!(!sees(&g, BLUE, RED), "hidden from another bush");
        place(&mut g, BLUE, IN_BUSH_2);
        assert!(sees(&g, BLUE, RED) && sees(&g, RED, BLUE), "same bush");
        // Stays true through a tick.
        g.tick();
        assert!(sees(&g, BLUE, RED));
    }

    #[test]
    fn sees_point_follows_the_rules_for_units() {
        let mut g = sandbox();
        let clear = Vec2::new(2350.0, 6300.0);
        place(&mut g, BLUE, WEST_OF_BLOCK);
        assert!(!sees_point(&g, Team::Blue, EAST_OF_BLOCK), "behind a wall");
        assert!(sees_point(&g, Team::Blue, clear), "in the open");
        assert!(!sees_point(&g, Team::Red, clear), "Red does not share it");
        let far = WEST_OF_BLOCK + Vec2::new(0.0, -(vb().champion_sight + 200.0));
        assert!(g.map.grid.line_of_sight(WEST_OF_BLOCK, far));
        assert!(!sees_point(&g, Team::Blue, far), "beyond sight");
        place(&mut g, BLUE, OUTSIDE_BUSH);
        assert!(
            !sees_point(&g, Team::Blue, IN_BUSH),
            "in a bush, from outside"
        );
        place(&mut g, BLUE, OTHER_BUSH);
        assert!(!sees_point(&g, Team::Blue, IN_BUSH), "from another bush");
        place(&mut g, BLUE, IN_BUSH_2);
        assert!(sees_point(&g, Team::Blue, IN_BUSH), "from the same bush");
    }

    #[test]
    fn ward_in_bush_reveals_bush() {
        let mut g = sandbox();
        place(&mut g, RED, IN_BUSH);
        place(&mut g, BLUE, OUTSIDE_BUSH);
        assert!(!sees(&g, BLUE, RED));
        // A ward in another bush does not help.
        spawn_ward(&mut g, BLUE, WardKind::Stealth, OTHER_BUSH);
        assert!(!sees(&g, BLUE, RED));
        ward(&mut g, BLUE, IN_BUSH_2, WardKind::Stealth).unwrap();
        g.tick();
        assert!(sees(&g, BLUE, RED));
        // The ward keeps the bush in sight after the champion leaves.
        home(&mut g, BLUE);
        g.tick();
        assert!(sees(&g, BLUE, RED));
    }

    #[test]
    fn damage_from_bush_reveals_for_1s() {
        let mut g = sandbox();
        place(&mut g, RED, IN_BUSH);
        place(&mut g, BLUE, OUTSIDE_BUSH);
        let (blue, red) = (g.champion_id(BLUE), g.champion_id(RED));
        // Damage from outside a bush, or to a minion, reveals nothing.
        g.apply_damage(red, 10.0, DamageType::Physical, Some(blue));
        let minion = spawn_dummy(&mut g, Some(Team::Blue), IN_BUSH_2, 1000.0);
        g.apply_damage(minion, 10.0, DamageType::Physical, Some(red));
        let revealed = |g: &Game, id| {
            g.unit(id)
                .unwrap()
                .statuses
                .iter()
                .any(|s| s.kind == StatusKind::Revealed)
        };
        assert!(!revealed(&g, blue) && !revealed(&g, red));
        g.units.retain(|u| u.id != minion);

        g.apply_damage(blue, 10.0, DamageType::Physical, Some(red));
        assert!(revealed(&g, red));
        let reveal = secs(vb().reveal_secs);
        g.advance(reveal);
        assert!(sees(&g, BLUE, RED), "revealed for {reveal} ticks");
        g.tick();
        assert!(!sees(&g, BLUE, RED));
        assert!(!revealed(&g, red));

        // A real basic attack from the bush reveals the same way, once it lands.
        let quill = Seat(8);
        place(&mut g, quill, IN_BUSH_2);
        attack(&mut g, quill, blue).unwrap();
        for _ in 0..secs(3.0) {
            g.tick();
            if g.champion_state(BLUE).last_damaged_by[quill.0 as usize].is_some() {
                break;
            }
            assert!(!sees(&g, BLUE, quill));
        }
        assert!(sees(&g, BLUE, quill), "revealed by its basic attack");
    }

    #[test]
    fn monsters_give_no_vision() {
        let mut g = sandbox();
        let p = open_point(0);
        let m = spawn_monster(&mut g, p, 1000.0);
        place(&mut g, RED, p + Vec2::new(200.0, 0.0));
        g.tick();
        // The monster shows nobody Red's champion and is seen only by Red.
        assert_eq!(g.champion(RED).visible_to, [false, true]);
        assert_eq!(g.unit(m).unwrap().visible_to, [false, true]);
        place(&mut g, BLUE, p - Vec2::new(200.0, 0.0));
        g.tick();
        assert_eq!(g.unit(m).unwrap().visible_to, [true, true]);
        home(&mut g, RED);
        home(&mut g, BLUE);
        g.tick();
        assert_eq!(g.unit(m).unwrap().visible_to, [false, false]);
    }

    #[test]
    fn structures_always_visible() {
        let mut g = sandbox();
        g.tick();
        let structures: Vec<UnitId> = g
            .units
            .iter()
            .filter(|u| matches!(u.kind, UnitKind::Structure(_)))
            .map(|u| u.id)
            .collect();
        assert_eq!(structures.len(), 30);
        for &id in &structures {
            assert_eq!(g.unit(id).unwrap().visible_to, [true, true]);
        }
        let first = structures[0];
        g.apply_damage(first, 1.0e6, DamageType::True, None);
        g.tick();
        let u = g.unit(first).unwrap();
        assert!(!u.alive);
        assert_eq!(u.visible_to, [true, true]);
        // Champions in their fountains see only their own team.
        assert_eq!(g.champion(BLUE).visible_to, [true, false]);
        assert_eq!(g.champion(RED).visible_to, [false, true]);
    }

    #[test]
    fn stealth_ward_hidden_unless_enemy_sentry_near() {
        let mut g = sandbox();
        let reach = vb().sentry_ward_sight + 2.0 * g.balance().combat.ward_radius;
        let stealth = spawn_ward(&mut g, BLUE, WardKind::Stealth, lane(0.0));
        // Red's champion stands on it and still cannot see it.
        place(&mut g, RED, lane(50.0));
        assert!(!is_visible(&g, Team::Red, stealth));
        let far = spawn_ward(&mut g, RED, WardKind::Sentry, lane(reach + 10.0));
        assert!(!is_visible(&g, Team::Red, stealth), "sentry out of range");
        g.units.retain(|u| u.id != far);
        let sentry = spawn_ward(&mut g, RED, WardKind::Sentry, lane(reach - 10.0));
        assert!(is_visible(&g, Team::Red, stealth));
        // Sentry wards are seen like any unit: here by the stealth ward.
        assert!(is_visible(&g, Team::Blue, sentry));
        // A wall blocks the sentry.
        g.units.retain(|u| u.id != sentry && u.id != stealth);
        let grid = &g.map.grid;
        assert!(BLOCK_WEST_EDGE.distance(BLOCK_EAST_EDGE) < reach);
        assert!(grid.is_walkable(BLOCK_WEST_EDGE) && grid.is_walkable(BLOCK_EAST_EDGE));
        assert!(!grid.line_of_sight(BLOCK_EAST_EDGE, BLOCK_WEST_EDGE));
        let stealth = spawn_ward(&mut g, BLUE, WardKind::Stealth, BLOCK_WEST_EDGE);
        spawn_ward(&mut g, RED, WardKind::Sentry, BLOCK_EAST_EDGE);
        assert!(!is_visible(&g, Team::Red, stealth));
    }

    #[test]
    fn ward_charges_and_recharge() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        let b = vb();
        assert_eq!(charges(&g, BLUE), b.ward_charges);
        let at = |i: usize| p + Vec2::new(100.0 * i as f32, 0.0);
        for i in 0..2 {
            ward(&mut g, BLUE, at(i), WardKind::Stealth).unwrap();
        }
        assert_eq!(charges(&g, BLUE), 0);
        assert_eq!(
            ward(&mut g, BLUE, at(2), WardKind::Stealth),
            Err(Reject::NoCharges)
        );
        let recharge = secs(b.ward_recharge_secs);
        g.advance(recharge - 1);
        assert_eq!(charges(&g, BLUE), 0);
        g.advance(1);
        assert_eq!(charges(&g, BLUE), 1);
        ward(&mut g, BLUE, at(2), WardKind::Stealth).unwrap();
        assert_eq!(charges(&g, BLUE), 0);
        // The next charge keeps its own schedule: one per 120 s since the first use.
        g.advance(recharge);
        assert_eq!(charges(&g, BLUE), 1);
        g.advance(recharge);
        assert_eq!(charges(&g, BLUE), 2);
        g.advance(2 * recharge);
        assert_eq!(charges(&g, BLUE), 2, "capped");
        // Charges recharge while dead too.
        ward(&mut g, BLUE, at(3), WardKind::Stealth).unwrap();
        g.advance(recharge - 10);
        let id = g.champion_id(BLUE);
        g.apply_damage(id, 1.0e6, DamageType::True, None);
        g.advance(10);
        assert!(!g.champion(BLUE).alive);
        assert_eq!(charges(&g, BLUE), 2);
    }

    #[test]
    fn third_stealth_ward_limit_removes_oldest() {
        let balance = Balance {
            vision: VisionBalance {
                ward_charges: 5,
                ..vb()
            },
            ..Balance::default()
        };
        let mut g = Game::new(GameConfig {
            balance: Arc::new(balance),
            ..GameConfig::sandbox(0)
        });
        let p = open_point(0);
        place(&mut g, BLUE, p);
        place(&mut g, Seat(1), p);
        let at = |i: usize| p + Vec2::new(100.0 * i as f32, 0.0);
        for i in 0..3 {
            ward(&mut g, BLUE, at(i), WardKind::Stealth).unwrap();
        }
        // Another champion's ward does not count toward Blue's limit.
        ward(&mut g, Seat(1), at(3), WardKind::Stealth).unwrap();
        let first = wards_of(&g, BLUE, WardKind::Stealth);
        assert_eq!(first.len(), 3);
        ward(&mut g, BLUE, at(4), WardKind::Stealth).unwrap();
        let now = wards_of(&g, BLUE, WardKind::Stealth);
        assert_eq!(now.len(), 3);
        assert!(g.unit(first[0]).is_none(), "the oldest is gone");
        assert_eq!(now[..2], first[1..]);
        assert_eq!(g.unit(now[2]).unwrap().pos, at(4));
        assert_eq!(wards_of(&g, Seat(1), WardKind::Stealth).len(), 1);
    }

    #[test]
    fn one_sentry_per_champion() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        assert_eq!(
            ward(&mut g, BLUE, p, WardKind::Sentry),
            Err(Reject::NotOwned)
        );
        give_sentries(&mut g, BLUE, 2);
        ward(&mut g, BLUE, p + Vec2::new(100.0, 0.0), WardKind::Sentry).unwrap();
        let first = wards_of(&g, BLUE, WardKind::Sentry);
        assert_eq!(first.len(), 1);
        assert_eq!(
            g.champion_state(BLUE).items[0].map(|s| s.count),
            Some(1),
            "one used"
        );
        ward(&mut g, BLUE, p + Vec2::new(200.0, 0.0), WardKind::Sentry).unwrap();
        let second = wards_of(&g, BLUE, WardKind::Sentry);
        assert_eq!(second.len(), 1);
        assert_ne!(second, first);
        assert_eq!(g.champion_state(BLUE).items[0], None, "slot emptied");
        assert_eq!(
            charges(&g, BLUE),
            vb().ward_charges,
            "no stealth charge used"
        );
        // Sentry wards do not expire.
        g.advance(secs(vb().stealth_ward_secs) * 3);
        assert_eq!(wards_of(&g, BLUE, WardKind::Sentry), second);
    }

    /// A ward its owner's next ward replaces goes the way one that dies in sight does:
    /// an enemy whose team saw it drops an attack order on it on the next tick, rather
    /// than heading for where it stood until `lose_target_secs` runs out. An enemy
    /// whose team had lost sight of it keeps the order.
    #[test]
    fn replaced_ward_ends_an_attack_on_it_at_once_where_seen() {
        let p = open_point(0);
        // Red's order once Blue replaces the sentry Red attacks, with Red sent home
        // out of its sight first or not.
        let after_replacing = |sent_home: bool| {
            let mut g = sandbox();
            place(&mut g, BLUE, p);
            give_sentries(&mut g, BLUE, 2);
            ward(&mut g, BLUE, p + east(100.0), WardKind::Sentry).unwrap();
            let w = wards_of(&g, BLUE, WardKind::Sentry)[0];
            place(&mut g, RED, p + east(700.0));
            attack(&mut g, RED, w).unwrap();
            g.tick();
            if sent_home {
                home(&mut g, RED);
            }
            assert_eq!(is_visible(&g, Team::Red, w), !sent_home);
            ward(&mut g, BLUE, p - east(100.0), WardKind::Sentry).unwrap();
            assert!(g.unit(w).is_none(), "replaced");
            g.tick();
            (g.champion_state(RED).order.clone(), w)
        };
        let (order, _) = after_replacing(false);
        assert_eq!(order, StandingOrder::Hold);
        let (order, w) = after_replacing(true);
        assert_eq!(
            order,
            StandingOrder::AttackUnit {
                target: w,
                cast: vec![]
            }
        );
    }

    #[test]
    fn ward_dies_after_3_attacks() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        give_sentries(&mut g, BLUE, 1);
        ward(&mut g, BLUE, p + Vec2::new(100.0, 0.0), WardKind::Sentry).unwrap();
        let w = wards_of(&g, BLUE, WardKind::Sentry)[0];
        home(&mut g, BLUE);
        place(&mut g, RED, p);
        let gold = g.champion_state(RED).gold;
        // Abilities and Smite cannot touch a ward.
        learn_all(&mut g, Seat(6));
        place(&mut g, Seat(6), p);
        let thorn_q = issue_cast(&mut g, Seat(6), Slot::Q, CastTarget::Unit(w));
        assert_eq!(thorn_q, Err(Reject::InvalidTarget));
        let smite = g.issue(Seat(6), Command::Act(Action::Smite(w)));
        assert_eq!(smite, Err(Reject::InvalidTarget));
        home(&mut g, Seat(6));

        attack(&mut g, RED, w).unwrap();
        let mut hp = vec![g.unit(w).unwrap().hp];
        for _ in 0..secs(10.0) {
            g.tick();
            let now = g.unit(w).map_or(0.0, |u| u.hp);
            if now != *hp.last().unwrap() {
                hp.push(now);
            }
        }
        assert_eq!(hp, vec![3.0, 2.0, 1.0, 0.0]);
        assert!(g.unit(w).is_none(), "removed");
        assert_eq!(g.champion_state(RED).order, StandingOrder::Hold);
        assert_eq!(g.champion_state(RED).gold, gold, "no gold for a ward");
    }

    #[test]
    fn stealth_ward_expires_after_90s() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        ward(&mut g, BLUE, p, WardKind::Stealth).unwrap();
        home(&mut g, BLUE);
        let w = wards_of(&g, BLUE, WardKind::Stealth)[0];
        let life = secs(vb().stealth_ward_secs);
        g.advance(life - 1);
        assert!(g.unit(w).is_some());
        assert!(sees_point(&g, Team::Blue, p));
        g.advance(1);
        assert!(g.unit(w).is_none());
        // Its sight went with it: no vision from a ward that is gone.
        assert!(!sees_point(&g, Team::Blue, p));
    }

    /// A Red stealth ward that Blue's sentry first covers on the tick its lifetime ends
    /// is gone before Blue ever observes it, so it must change nothing Blue observes,
    /// observed ids included.
    #[test]
    fn ward_expiring_as_first_seen_changes_no_observation() {
        let p = open_point(0);
        let world = |red_ward: bool| {
            let mut g = sandbox();
            place(&mut g, BLUE, p);
            give_sentries(&mut g, BLUE, 1);
            if red_ward {
                let w = spawn_ward(&mut g, RED, WardKind::Stealth, p + Vec2::new(300.0, 0.0));
                assert!(!is_visible(&g, Team::Blue, w));
                let last = g.tick;
                match &mut g.unit_mut(w).unwrap().kind {
                    UnitKind::Ward(state) => state.expires_at = Some(last + 1),
                    _ => unreachable!(),
                }
            }
            // Blue's sentry first covers the ward in the vision phase of its last tick.
            ward(&mut g, BLUE, p + Vec2::new(200.0, 0.0), WardKind::Sentry).unwrap();
            g
        };
        let (mut a, mut b) = (world(true), world(false));
        assert_team_sees_alike(&mut a, &mut b, Team::Blue, 5);
        // A Red minion Blue sees later gets the same observed id in both worlds.
        for g in [&mut a, &mut b] {
            spawn_dummy(g, Some(Team::Red), p + Vec2::new(0.0, 300.0), 100.0);
        }
        assert_team_sees_alike(&mut a, &mut b, Team::Blue, 20);
    }

    #[test]
    fn place_ward_out_of_range_rejected() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        let range = vb().ward_place_range;
        let too_far = p + Vec2::new(range + 1.0, 0.0);
        assert!(g.map.grid.is_walkable(too_far));
        assert_eq!(
            ward(&mut g, BLUE, too_far, WardKind::Stealth),
            Err(Reject::OutOfRange)
        );
        // Measured from the champion's centre, like point casts.
        ward(&mut g, BLUE, p + Vec2::new(range, 0.0), WardKind::Stealth).unwrap();
        assert_eq!(charges(&g, BLUE), vb().ward_charges - 1);
        // Inside a wall, or not a point at all.
        place(&mut g, BLUE, WEST_OF_BLOCK);
        let wall = Vec2::new(2800.0, 5800.0);
        assert!(!g.map.grid.is_walkable(wall));
        for bad in [wall, Vec2::new(f32::NAN, 0.0)] {
            assert_eq!(
                ward(&mut g, BLUE, bad, WardKind::Stealth),
                Err(Reject::InvalidPoint)
            );
        }
        assert_eq!(
            charges(&g, BLUE),
            vb().ward_charges - 1,
            "rejects cost nothing"
        );
        let id = g.champion_id(BLUE);
        g.apply_damage(id, 1.0e6, DamageType::True, None);
        g.tick();
        assert_eq!(
            ward(&mut g, BLUE, WEST_OF_BLOCK, WardKind::Stealth),
            Err(Reject::Dead)
        );
    }

    #[test]
    fn attack_not_visible_rejected() {
        let mut g = sandbox();
        let thorn = Seat(1);
        place(&mut g, thorn, WEST_OF_BLOCK);
        place(&mut g, RED, EAST_OF_BLOCK);
        let red = g.champion_id(RED);
        assert_eq!(attack(&mut g, thorn, red), Err(Reject::NotVisible));
        assert_eq!(g.champion_state(thorn).order, StandingOrder::Hold);
        // Unit-targeted abilities, in range or not, and Smite.
        learn_all(&mut g, thorn);
        for slot in [Slot::Q, Slot::R] {
            let cast = issue_cast(&mut g, thorn, slot, CastTarget::Unit(red));
            assert_eq!(cast, Err(Reject::NotVisible), "{slot:?}");
        }
        let monster = spawn_monster(&mut g, EAST_OF_BLOCK + Vec2::new(0.0, 100.0), 1000.0);
        let smite = g.issue(thorn, Command::Act(Action::Smite(monster)));
        assert_eq!(smite, Err(Reject::NotVisible));
        assert_eq!(g.champion_state(thorn).ready_at, [0; 4], "nothing paid");
        // Seen, the same orders go through.
        place(&mut g, thorn, EAST_OF_BLOCK + Vec2::new(100.0, -200.0));
        assert_eq!(attack(&mut g, thorn, red), Ok(()));
        assert_eq!(g.issue(thorn, Command::Act(Action::Smite(monster))), Ok(()));
    }

    /// Every command that names a unit answers `NotVisible` for any id the team
    /// cannot see, whether the unit is alive, dead, removed, or never existed, so a
    /// reject never tells a seat anything about units out of its sight.
    #[test]
    fn hidden_targets_reject_alike() {
        let mut g = sandbox();
        let thorn = Seat(6);
        learn_all(&mut g, thorn);
        let p = open_point(0);
        place(&mut g, RED, p);
        place(&mut g, thorn, p + Vec2::new(0.0, 100.0));
        // A hidden live stealth ward, one that is gone, and an id never used.
        let live = spawn_ward(&mut g, BLUE, WardKind::Stealth, p + Vec2::new(100.0, 0.0));
        let gone = spawn_ward(&mut g, BLUE, WardKind::Stealth, p + Vec2::new(150.0, 0.0));
        g.units.retain(|u| u.id != gone);
        let never = UnitId(999_999);
        for id in [live, gone, never] {
            assert_eq!(attack(&mut g, RED, id), Err(Reject::NotVisible), "{id:?}");
        }
        // A dead enemy champion is out of sight too.
        let blue = g.champion_id(BLUE);
        place(&mut g, BLUE, p + Vec2::new(-200.0, 0.0));
        g.apply_damage(blue, 1.0e6, DamageType::True, None);
        g.tick();
        assert!(!g.champion(BLUE).alive);
        assert_eq!(attack(&mut g, RED, blue), Err(Reject::NotVisible));

        // A camp out of sight, alive or cleared, answers the same to Smite and to a
        // unit-targeted ability (Thorn's Q).
        let camp = EAST_OF_BLOCK;
        place(&mut g, thorn, WEST_OF_BLOCK);
        place(&mut g, RED, WEST_OF_BLOCK);
        let monster = spawn_monster(&mut g, camp, 1000.0);
        let cleared = spawn_monster(&mut g, camp + Vec2::new(0.0, 100.0), 10.0);
        g.apply_damage(cleared, 100.0, DamageType::True, None);
        g.tick();
        assert!(g.unit(cleared).is_none());
        for id in [monster, cleared, never] {
            let smite = g.issue(thorn, Command::Act(Action::Smite(id)));
            assert_eq!(smite, Err(Reject::NotVisible), "{id:?}");
            let q = issue_cast(&mut g, thorn, Slot::Q, CastTarget::Unit(id));
            assert_eq!(q, Err(Reject::NotVisible), "{id:?}");
            assert_eq!(attack(&mut g, thorn, id), Err(Reject::NotVisible), "{id:?}");
        }

        // Units the team sees but may not target are still `InvalidTarget`.
        let ally = g.champion_id(RED);
        assert_eq!(attack(&mut g, thorn, ally), Err(Reject::InvalidTarget));
        let smite_ally = g.issue(thorn, Command::Act(Action::Smite(ally)));
        assert_eq!(smite_ally, Err(Reject::InvalidTarget));
        let tower = g
            .units
            .iter()
            .find(|u| u.team == Some(Team::Blue))
            .unwrap()
            .id;
        let smite_tower = g.issue(thorn, Command::Act(Action::Smite(tower)));
        assert_eq!(smite_tower, Err(Reject::InvalidTarget));
        assert_eq!(g.champion_state(thorn).ready_at, [0; 4], "nothing paid");
        assert_eq!(g.champion_state(thorn).spell_ready_at, 0, "nothing paid");
    }

    /// The last sighting stays current while the chaser cannot act: stunned through
    /// a target's escape into a bush, it keeps the order for the time actually lost
    /// and heads for where it last saw the target.
    #[test]
    fn out_of_sight_clock_runs_while_chaser_is_stunned() {
        let mut g = sandbox();
        let start = Vec2::new(2200.0, 6000.0);
        let first = Vec2::new(2200.0, 6300.0);
        let later = Vec2::new(2350.0, 6300.0);
        assert!(g.map.grid.bush_at(later).is_none());
        place(&mut g, BLUE, start);
        place(&mut g, RED, first);
        let red = g.champion_id(RED);
        attack(&mut g, BLUE, red).unwrap();
        let order = g.champion_state(BLUE).order.clone();
        let stun = secs(1.0);
        let (me, expires_at) = (g.champion_id(BLUE), g.tick + stun);
        g.unit_mut(me).unwrap().statuses.push(crate::unit::Status {
            kind: StatusKind::Stun,
            expires_at,
            source: Some(red),
        });
        // Red steps aside in sight, then into the bush near the end of the stun.
        g.advance(5);
        place(&mut g, RED, later);
        assert!(sees(&g, BLUE, RED));
        g.advance(5);
        place(&mut g, RED, IN_BUSH);
        let hidden_at = g.tick;
        g.advance(stun - 10);
        // The stun is over and Red has been hidden for less than `lose_target_secs`,
        // so the order stands and the chaser makes for Red's last position in sight.
        g.tick();
        assert!(!g.champion(BLUE).is_stunned());
        assert_eq!(g.champion_state(BLUE).order, order);
        assert_eq!(
            g.champion_state(BLUE).attack_seen,
            Some((hidden_at - 1, later))
        );
        assert_eq!(g.champion(BLUE).path.last(), Some(&later));
        // It ends on the tick Red has been out of sight for the full time.
        let drop = secs(vb().lose_target_secs);
        g.advance(hidden_at + drop - 1 - g.tick);
        assert_eq!(g.champion_state(BLUE).order, order);
        g.tick();
        assert_eq!(g.champion_state(BLUE).order, StandingOrder::Hold);
    }

    #[test]
    fn attack_order_drops_after_target_hidden_1s() {
        let mut g = sandbox();
        let start = Vec2::new(2200.0, 6000.0);
        let target = Vec2::new(2200.0, 6300.0);
        assert!(g.map.grid.line_of_sight(start, target));
        place(&mut g, BLUE, start);
        place(&mut g, RED, target);
        let red = g.champion_id(RED);
        attack(&mut g, BLUE, red).unwrap();
        g.tick();
        let order = g.champion_state(BLUE).order.clone();
        let drop = secs(vb().lose_target_secs);

        // Into the bush: the chaser heads for where it last saw Red, and in range
        // of a target it cannot see it does not attack.
        place(&mut g, RED, IN_BUSH);
        assert!(!sees(&g, BLUE, RED));
        let hp = g.champion(RED).hp;
        g.advance(drop - 1);
        assert_eq!(g.champion_state(BLUE).order, order);
        let me = g.champion(BLUE);
        assert!(me.pos.distance(target) < 1.0, "at the last sighting");
        assert!(me.in_range(g.champion(RED), me.stats.attack_range));
        g.tick();
        assert_eq!(g.champion_state(BLUE).order, StandingOrder::Hold);
        assert_eq!(g.champion(RED).hp, hp);

        // Back in sight before the limit, the order stands.
        place(&mut g, RED, target);
        attack(&mut g, BLUE, red).unwrap();
        g.tick();
        place(&mut g, RED, IN_BUSH);
        g.advance(drop - 1);
        place(&mut g, RED, target);
        g.advance(drop);
        assert_eq!(g.champion_state(BLUE).order, order);
    }

    #[test]
    fn minions_and_towers_target_only_what_their_team_sees() {
        let mut g = sandbox();
        // Beside Blue's top outer tower: a bush in its range and open lane ground.
        let (in_bush, open) = (Vec2::new(1300.0, 7700.0), Vec2::new(1000.0, 7700.0));
        assert!(g.map.grid.bush_at(in_bush).is_some());
        assert!(g.map.grid.bush_at(open).is_none());
        let kind = StructureKind::Tower {
            lane: Lane::Top,
            tier: TowerTier::Outer,
        };
        let tower = crate::structures::structure_id(&g, Team::Blue, kind).unwrap();
        let at = Vec2::new(900.0, 7700.0);
        let minion = spawn_lane_minion(&mut g, Team::Blue, Lane::Top, MinionKind::Melee, at);
        let targets = |g: &Game| {
            let m = match &g.unit(minion).unwrap().kind {
                UnitKind::Minion(m) => m.aggro_target,
                _ => unreachable!(),
            };
            let t = match &g.unit(tower).unwrap().kind {
                UnitKind::Structure(s) => s.last_target,
                _ => unreachable!(),
            };
            (m, t)
        };
        place(&mut g, RED, in_bush);
        let red = g.champion_id(RED);
        for _ in 0..5 {
            g.tick();
            assert_eq!(targets(&g), (None, None), "hidden in the bush");
        }
        place(&mut g, RED, open);
        g.tick();
        assert_eq!(targets(&g), (Some(red), Some(red)));
        // Back in the bush: both let go.
        place(&mut g, RED, in_bush);
        g.tick();
        assert_eq!(targets(&g), (None, None));
    }

    /// Just south of `OUTSIDE_BUSH`, in a clear line with it and with `IN_BUSH`.
    const BELOW_BUSH: Vec2 = Vec2 {
        x: 2200.0,
        y: 5800.0,
    };

    /// Moves unit `id` into the bush, out of Blue's sight.
    fn hide_in_bush(g: &mut Game, id: UnitId) {
        g.unit_mut(id).unwrap().pos = IN_BUSH;
        vision_phase(g);
        assert!(!is_visible(g, Team::Blue, id));
    }

    /// Fog never stops what is already on its way: an attack projectile and a dash
    /// after a unit both reach a Red dummy that steps into a bush, out of Blue's
    /// sight, after they set off.
    #[test]
    fn projectiles_and_dashes_follow_a_target_out_of_sight() {
        let (quill, thorn) = (Seat(3), Seat(1));
        let mut g = sandbox();
        place(&mut g, quill, BELOW_BUSH);
        let d = spawn_dummy(&mut g, Some(Team::Red), OUTSIDE_BUSH, 1000.0);
        attack(&mut g, quill, d).unwrap();
        while g.projectiles.is_empty() {
            assert!(g.tick < secs(2.0), "no attack launched");
            g.tick();
        }
        hide_in_bush(&mut g, d);
        run_secs(&mut g, 1.0);
        assert!(g.projectiles.is_empty());
        assert_eq!(hp(&g, d), 1000.0 - g.champion(quill).stats.ad);

        let mut g = sandbox();
        place(&mut g, thorn, BELOW_BUSH);
        learn_all(&mut g, thorn);
        let d = spawn_dummy(&mut g, Some(Team::Red), OUTSIDE_BUSH, 1000.0);
        issue_cast(&mut g, thorn, Slot::Q, CastTarget::Unit(d)).unwrap();
        g.tick();
        assert!(g.champion(thorn).dash.is_some());
        hide_in_bush(&mut g, d);
        let me = g.champion_id(thorn);
        finish_dash(&mut g, me);
        g.tick();
        assert!(hp(&g, d) < 1000.0, "struck");
        let touching = g.champion(thorn).radius + g.unit(d).unwrap().radius;
        assert!(g.champion(thorn).pos.distance(IN_BUSH) <= touching + 1.0);
    }

    /// Skillshots and zones hit whatever they touch, seen or not: a line projectile
    /// and a damage zone of Blue's both hit a Red dummy hidden in a bush.
    #[test]
    fn skillshots_and_zones_hit_units_out_of_sight() {
        let mut g = sandbox();
        place(&mut g, Seat(2), BELOW_BUSH);
        let vesper = g.champion_id(Seat(2));
        let d = spawn_dummy(&mut g, Some(Team::Red), IN_BUSH, 1000.0);
        assert!(!is_visible(&g, Team::Blue, d));
        g.projectiles.push(Projectile {
            owner: vesper,
            team: Team::Blue,
            pos: BELOW_BUSH,
            speed: 1500.0,
            kind: ProjectileKind::Line {
                cast: None,
                dir: (IN_BUSH - BELOW_BUSH).normalized(),
                remaining: 1000.0,
                width: 60.0,
                hits: LineHits::FirstEnemy,
                damage: 100.0,
                dtype: DamageType::True,
                on_hit: OnHit::None,
            },
        });
        run_secs(&mut g, 1.0);
        assert!(g.projectiles.is_empty());
        assert_eq!(hp(&g, d), 900.0);
        g.zones.push(damage_zone(&g, vesper, IN_BUSH, 1));
        g.tick();
        assert_eq!(hp(&g, d), 850.0);
        assert!(!is_visible(&g, Team::Blue, d));
    }

    /// A Blue zone around `center` dealing 50 true damage every tick for `ticks`.
    fn damage_zone(g: &Game, source: UnitId, center: Vec2, ticks: Tick) -> Zone {
        Zone {
            cast: None,
            team: Team::Blue,
            area: Area::Circle {
                center,
                radius: 100.0,
            },
            starts_at: g.tick,
            ends_at: g.tick + ticks,
            pulse_every: 1,
            next_pulse: g.tick,
            effect: ZoneEffect::Damage {
                amount: 50.0,
                dtype: DamageType::True,
                on_hit: OnHit::None,
            },
            source,
            follows_source: false,
        }
    }

    /// Only champions' basic attacks harm a ward: a damage zone on a Red sentry ward
    /// leaves it be, a line projectile passes over it to the dummy behind, and Blue's
    /// minion and tower beside it, which see it, never target it.
    #[test]
    fn wards_are_immune_to_zones_lines_minions_and_towers() {
        let mut g = sandbox();
        // Beside Blue's top outer tower, in its range, as in
        // `minions_and_towers_target_only_what_their_team_sees`.
        let kind = StructureKind::Tower {
            lane: Lane::Top,
            tier: TowerTier::Outer,
        };
        let tower = crate::structures::structure_id(&g, Team::Blue, kind).unwrap();
        let at = Vec2::new(900.0, 7700.0);
        let minion = spawn_lane_minion(&mut g, Team::Blue, Lane::Top, MinionKind::Melee, at);
        g.unit_mut(minion).unwrap().base.move_speed = 0.0;
        let spot = at + east(100.0);
        let w = spawn_ward(&mut g, RED, WardKind::Sentry, spot);
        assert!(is_visible(&g, Team::Blue, w));
        let behind = spawn_dummy(&mut g, Some(Team::Red), spot + east(300.0), 1000.0);
        let blue = g.champion_id(BLUE);
        let zone = damage_zone(&g, blue, spot, secs(3.0));
        g.zones.push(zone);
        g.projectiles.push(Projectile {
            owner: blue,
            team: Team::Blue,
            pos: at,
            speed: 1500.0,
            kind: ProjectileKind::Line {
                cast: None,
                dir: Vec2::new(1.0, 0.0),
                remaining: 1000.0,
                width: 60.0,
                hits: LineHits::FirstEnemy,
                damage: 100.0,
                dtype: DamageType::True,
                on_hit: OnHit::None,
            },
        });
        for _ in 0..secs(3.0) {
            g.tick();
            let m = match &g.unit(minion).unwrap().kind {
                UnitKind::Minion(m) => m.aggro_target,
                _ => unreachable!(),
            };
            let t = match &g.unit(tower).unwrap().kind {
                UnitKind::Structure(s) => s.last_target,
                _ => unreachable!(),
            };
            assert_ne!(m, Some(w), "minion");
            assert_ne!(g.unit(minion).unwrap().attack.target, Some(w), "minion");
            assert_ne!(t, Some(w), "tower");
        }
        assert_eq!(hp(&g, w), g.balance().vision.ward_hp);
        assert_eq!(hp(&g, behind), 900.0);
    }

    #[test]
    fn state_hash_covers_wards_and_charges() {
        let p = open_point(0);
        let with_ward = |seat: Seat, kind: WardKind| {
            let mut g = sandbox();
            add_ward(&mut g, seat, kind, p);
            g
        };
        let base = with_ward(BLUE, WardKind::Stealth);
        let hash = base.state_hash();
        assert_eq!(with_ward(BLUE, WardKind::Stealth).state_hash(), hash);
        assert_ne!(with_ward(BLUE, WardKind::Sentry).state_hash(), hash);
        assert_ne!(with_ward(Seat(1), WardKind::Stealth).state_hash(), hash);
        let mut g = base.clone();
        let w = g.units.last().unwrap().id;
        if let UnitKind::Ward(state) = &mut g.unit_mut(w).unwrap().kind {
            state.expires_at = state.expires_at.map(|t| t + 1);
        }
        assert_ne!(g.state_hash(), hash);
        let mut g = base.clone();
        let id = g.champion_id(BLUE);
        g.unit_mut(id).unwrap().champion_mut().unwrap().ward_charges -= 1;
        assert_ne!(g.state_hash(), hash);
    }

    /// Wall-clock benchmark, kept out of CI. Run locally with `cargo test --release -p moba-core -- --ignored bench_ --test-threads 1 --nocapture`.
    #[test]
    #[ignore]
    fn bench_vision_phase() {
        // A mid-game state: waves have met in every lane, camps are up, every
        // champion stands at its lane's front or in its jungle, and each champion
        // has a stealth ward and each support a sentry ward out.
        let mut g = Game::new(GameConfig::default());
        g.advance(secs(210.0));
        let map = Arc::clone(&g.map);
        for seat in Seat::ALL {
            let team = seat.team().index();
            let pos = match seat.role() {
                Role::Top => map.lanes[team][0][3],
                Role::Mid => map.lanes[team][1][1],
                Role::Bot | Role::Support => map.lanes[team][2][3],
                Role::Jungle => map.camps[team * 6].pos,
            };
            let pos = map.grid.nearest_walkable(pos);
            place(&mut g, seat, pos);
            add_ward(
                &mut g,
                seat,
                WardKind::Stealth,
                pos + Vec2::new(150.0, 150.0),
            );
            if seat.role() == Role::Support {
                add_ward(
                    &mut g,
                    seat,
                    WardKind::Sentry,
                    pos + Vec2::new(-150.0, 150.0),
                );
            }
        }
        let count = |f: fn(&UnitKind) -> bool| g.units.iter().filter(|u| f(&u.kind)).count();
        let minions = count(|k| matches!(k, UnitKind::Minion(_)));
        let wards = count(|k| matches!(k, UnitKind::Ward(_)));
        let iters = 2000;
        let start = std::time::Instant::now();
        for _ in 0..iters {
            vision_phase(&mut g);
        }
        let us = start.elapsed().as_secs_f64() * 1e6 / iters as f64;
        println!(
            "vision_phase: {} units ({minions} minions, {wards} wards): {us:.1} us per tick",
            g.units.len()
        );
        let ticks = 200;
        let start = std::time::Instant::now();
        g.advance(ticks);
        let tick_us = start.elapsed().as_secs_f64() * 1e6 / f64::from(ticks);
        println!("whole tick in the same state: {tick_us:.1} us");
        assert!(us < 500.0, "{us} us");
    }

    /// `team`'s champion at `champ` with a sentry ward at `sentry`, and the other
    /// team's champion and a stealth ward at `q`. Whether each unit is seen by the
    /// team it does not belong to: the other team's champion and stealth ward, then
    /// `team`'s champion and sentry ward.
    fn mirror_case(team: Team, champ: Vec2, sentry: Vec2, q: Vec2) -> [bool; 4] {
        let mut g = sandbox();
        let (me, them) = match team {
            Team::Blue => (BLUE, RED),
            Team::Red => (RED, BLUE),
        };
        place(&mut g, me, champ);
        place(&mut g, them, q);
        let s = spawn_ward(&mut g, me, WardKind::Sentry, sentry);
        let w = spawn_ward(&mut g, them, WardKind::Stealth, q);
        [
            sees(&g, me, them),
            is_visible(&g, team, w),
            sees(&g, them, me),
            is_visible(&g, team.other(), s),
        ]
    }

    #[test]
    fn vision_is_mirror_symmetric() {
        // Around the west jungle's lane-entrance bush (walls, bushes, a tower) and in
        // the open river; cell centres, so no point sits on a cell boundary.
        let grid = &crate::map::MapData::standard().grid;
        let centres = [Vec2::new(2225.0, 6325.0), Vec2::new(5025.0, 5525.0)];
        let mut seen = [0; 4];
        let mut cases = 0;
        for c in centres {
            let sentry = c + Vec2::new(50.0, 250.0);
            for dy in -8..=8 {
                for dx in -8..=8 {
                    let q = c + Vec2::new(dx as f32, dy as f32) * 150.0;
                    if !grid.is_walkable(q) {
                        continue;
                    }
                    let blue = mirror_case(Team::Blue, c, sentry, q);
                    let red = mirror_case(Team::Red, mirror(c), mirror(sentry), mirror(q));
                    assert_eq!(blue, red, "{c:?} {q:?}");
                    for (n, v) in seen.iter_mut().zip(blue) {
                        *n += usize::from(v);
                    }
                    cases += 1;
                }
            }
        }
        // Each unit is seen in some cases and hidden in others, so the sweep tests something.
        for n in seen {
            assert!(n > 0 && n < cases, "{seen:?} of {cases}");
        }
    }
}
