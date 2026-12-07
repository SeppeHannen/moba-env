//! Per-seat observations (spec section 7.3): what one seat's agent sees when it decides.
//!
//! An observation holds only what the seat's team sees (spec section 6.12) and public
//! state: every structure, the epic objectives' state and timers, the score, and
//! announcements. Allies' standing orders stay private. Times are in seconds, and
//! collections are in seat, observed id, map, or recording order.
//!
//! Unit ids are the team's observed ids (`obs_id`): a seat's agent reads them here
//! and names units with them in `Game::issue_observed`.

use crate::champions::ChampionKind;
use crate::events::Event;
use crate::game::{Game, Ping};
use crate::items::ItemSlot;
use crate::jungle;
use crate::map::{Objective, StructureKind};
use crate::math::Vec2;
use crate::obs_id::{self, TeamIds};
use crate::orders::{StandingOrder, WardKind};
use crate::stats::Stats;
use crate::structures;
use crate::types::{Lane, Seat, Slot, TICKS_PER_SEC, Team, Tick, UnitId};
use crate::unit::{ChampionState, MinionKind, MonsterKind, StatusKind, Unit, UnitKind};

/// What one seat sees at tick `tick`.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatObservation {
    pub seat: Seat,
    pub tick: Tick,
    pub game_secs: f32,
    pub me: SelfView,
    /// The seat's teammates, in seat order.
    pub allies: Vec<AllyView>,
    /// The enemy champions the team sees, in seat order.
    pub enemies: Vec<EnemyChampionView>,
    /// The team's own minions and wards, and the enemy minions and wards and neutral
    /// monsters it sees, in observed id order.
    pub units: Vec<UnitView>,
    /// Every structure, standing or not, in the map's order.
    pub structures: Vec<StructureView>,
    /// Ember, then Titan.
    pub objectives: Vec<ObjectiveView>,
    pub score: ScoreView,
    /// Announcements recorded at or after the `since` tick, in order.
    pub announcements: Vec<(Tick, Event)>,
    /// The team's pings placed at or after the `since` tick, in order.
    pub pings: Vec<Ping>,
}

/// The seat's own champion, in full.
#[derive(Clone, Debug, PartialEq)]
pub struct SelfView {
    pub id: UnitId,
    pub champion: ChampionKind,
    pub pos: Vec2,
    pub hp: f32,
    pub mana: f32,
    /// Effective stats, with items and statuses.
    pub stats: Stats,
    pub level: u8,
    pub xp: f32,
    pub skill_points: u8,
    /// Ability ranks, indexed by `Slot::index()`.
    pub ranks: [u8; 4],
    /// Seconds until each ability is ready (zero when it is), indexed by `Slot::index()`.
    pub cooldowns_secs: [f32; 4],
    pub flash_cd_secs: f32,
    /// The role summoner spell: Smite or Heal.
    pub spell_cd_secs: f32,
    pub items: [Option<ItemSlot>; 6],
    pub gold: f32,
    pub ward_charges: u8,
    pub order: StandingOrder,
    /// Buffs and debuffs; none while dead.
    pub statuses: Vec<StatusView>,
    /// While recalling: seconds until the champion is back in its fountain.
    pub recall_secs_left: Option<f32>,
    /// While dead: seconds until the champion is back.
    pub respawn_secs: Option<f32>,
    pub nearest_landmark: String,
}

/// A teammate's champion. Its standing order stays private.
#[derive(Clone, Debug, PartialEq)]
pub struct AllyView {
    pub seat: Seat,
    pub id: UnitId,
    pub champion: ChampionKind,
    pub pos: Vec2,
    pub hp: f32,
    pub max_hp: f32,
    pub mana: f32,
    pub level: u8,
    pub items: [Option<ItemSlot>; 6],
    /// Seconds until R is ready; `None` until R is learned.
    pub r_cd_secs: Option<f32>,
    pub flash_cd_secs: f32,
    pub spell_cd_secs: f32,
    /// While dead: seconds until the champion is back.
    pub respawn_secs: Option<f32>,
    pub nearest_landmark: String,
}

/// An enemy champion the team sees.
#[derive(Clone, Debug, PartialEq)]
pub struct EnemyChampionView {
    pub seat: Seat,
    pub id: UnitId,
    pub champion: ChampionKind,
    pub pos: Vec2,
    pub hp: f32,
    pub max_hp: f32,
    pub mana: f32,
    pub level: u8,
    pub items: [Option<ItemSlot>; 6],
    /// All its buffs and debuffs.
    pub statuses: Vec<StatusView>,
    pub nearest_landmark: String,
}

/// A buff or debuff. Who applied it is left out: that may be a unit the team cannot see.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusView {
    pub kind: StatusKind,
    pub secs_left: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitView {
    pub id: UnitId,
    /// `None` for neutral monsters.
    pub team: Option<Team>,
    pub kind: UnitViewKind,
    pub pos: Vec2,
    pub hp: f32,
    pub max_hp: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitViewKind {
    Minion(MinionKind, Lane),
    Monster(MonsterKind),
    Ward(WardKind),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructureView {
    pub id: UnitId,
    pub team: Team,
    pub kind: StructureKind,
    pub pos: Vec2,
    pub hp: f32,
    pub max_hp: f32,
    pub alive: bool,
    /// Standing and open to damage under the order of destruction (spec section 6.3).
    pub vulnerable: bool,
    /// A destroyed barracks: seconds until it is back.
    pub respawn_secs: Option<f32>,
}

/// An epic objective; its state and timer are public.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ObjectiveView {
    pub objective: Objective,
    pub alive: bool,
    /// While it is down: seconds until it spawns, when it will.
    pub respawn_secs: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScoreView {
    /// Indexed by `Team::index()`.
    pub teams: [TeamScore; 2],
    /// Seconds left on the seat's team's Titan blessing, while a living member holds it.
    pub titan_blessing_secs: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamScore {
    pub kills: u32,
    /// Enemy structures this team has destroyed.
    pub structures_destroyed: u32,
    pub ember_stacks: u8,
}

impl Game {
    /// What `seat` sees now. Announcements and pings are those recorded at or after
    /// tick `since`: pass the tick of the seat's previous observation. Every unit id
    /// in it is the team's observed id; bots and the harness read units only through
    /// `observe` and command them only through `issue_observed`.
    ///
    /// # Panics
    ///
    /// If `seat` is not one of `Seat::ALL` (`Seat(10)` and up). Unlike commands, which
    /// answer a bad seat with `Reject::InvalidTarget`, an observation has no error to
    /// return; a caller holding an untrusted seat checks it against `Seat::ALL` first.
    pub fn observe(&self, seat: Seat, since: Tick) -> SeatObservation {
        let team = seat.team();
        let sees = |u: &Unit| u.visible_to[team.index()];
        let ids = TeamIds::new(self, team);
        let mut units: Vec<UnitView> = self
            .units
            .iter()
            .filter(|u| sees(u))
            .filter_map(|u| unit_view(u, &ids))
            .collect();
        units.sort_by_key(|u| u.id);
        SeatObservation {
            seat,
            tick: self.tick,
            game_secs: self.game_secs(),
            me: self_view(self, seat, &ids),
            allies: Seat::ALL
                .into_iter()
                .filter(|&s| s.team() == team && s != seat)
                .map(|s| ally_view(self, s, &ids))
                .collect(),
            enemies: Seat::ALL
                .into_iter()
                .filter(|&s| s.team() != team && sees(self.champion(s)))
                .map(|s| enemy_view(self, s, &ids))
                .collect(),
            units,
            structures: self
                .units
                .iter()
                .filter_map(|u| structure_view(self, u, &ids))
                .collect(),
            objectives: [Objective::Ember, Objective::Titan]
                .map(|o| self.objective_view(o))
                .to_vec(),
            score: score_view(self, team),
            announcements: self
                .events
                .iter()
                .filter(|(t, e)| *t >= since && e.is_announcement())
                .map(|(t, e)| (*t, obs_id::observed_event(e)))
                .collect(),
            pings: self
                .pings
                .iter()
                .filter(|p| p.tick >= since && p.seat.team() == team)
                .copied()
                .collect(),
        }
    }

    /// Epic objective `o` as every seat sees it: whether it is up, and while it is
    /// down the seconds until it spawns, when it will.
    pub fn objective_view(&self, o: Objective) -> ObjectiveView {
        let spawn_at = self.jungle.objective_spawn_at[o as usize];
        ObjectiveView {
            objective: o,
            alive: jungle::objective_unit(self, o).is_some(),
            respawn_secs: spawn_at.map(|t| secs_left(self.tick, t)),
        }
    }
}

/// Seconds from tick `now` until tick `at`; zero once `at` has come.
fn secs_left(now: Tick, at: Tick) -> f32 {
    at.saturating_sub(now) as f32 / TICKS_PER_SEC as f32
}

/// A champion respawns during tick `respawn_at`, so it is back once that tick has run.
fn secs_to_respawn(now: Tick, c: &ChampionState) -> Option<f32> {
    c.respawn_at.map(|t| secs_left(now, t + 1))
}

fn statuses(u: &Unit, now: Tick) -> Vec<StatusView> {
    u.statuses
        .iter()
        .map(|s| StatusView {
            kind: s.kind,
            secs_left: secs_left(now, s.expires_at),
        })
        .collect()
}

fn landmark_name(game: &Game, p: Vec2) -> String {
    game.map
        .nearest_landmark(p)
        .map_or_else(String::new, |l| l.name.clone())
}

fn self_view(game: &Game, seat: Seat, ids: &TeamIds) -> SelfView {
    let now = game.tick;
    let u = game.champion(seat);
    let c = game.champion_state(seat);
    SelfView {
        id: ids.view(u.id),
        champion: c.champ,
        pos: u.pos,
        hp: u.hp,
        mana: u.mana,
        stats: u.stats,
        level: c.level,
        xp: c.xp,
        skill_points: c.skill_points,
        ranks: c.ranks,
        cooldowns_secs: c.ready_at.map(|t| secs_left(now, t)),
        flash_cd_secs: secs_left(now, c.flash_ready_at),
        spell_cd_secs: secs_left(now, c.spell_ready_at),
        items: c.items,
        gold: c.gold,
        ward_charges: c.ward_charges,
        order: obs_id::map_order(c.order.clone(), |id| ids.view(id)),
        // A dead champion's statuses no longer run down; respawning clears them.
        statuses: if u.alive {
            statuses(u, now)
        } else {
            Vec::new()
        },
        recall_secs_left: c.recall_done_at.map(|t| secs_left(now, t)),
        respawn_secs: secs_to_respawn(now, c),
        nearest_landmark: landmark_name(game, u.pos),
    }
}

fn ally_view(game: &Game, seat: Seat, ids: &TeamIds) -> AllyView {
    let now = game.tick;
    let u = game.champion(seat);
    let c = game.champion_state(seat);
    let r = Slot::R.index();
    AllyView {
        seat,
        id: ids.view(u.id),
        champion: c.champ,
        pos: u.pos,
        hp: u.hp,
        max_hp: u.stats.max_hp,
        mana: u.mana,
        level: c.level,
        items: c.items,
        r_cd_secs: (c.ranks[r] > 0).then(|| secs_left(now, c.ready_at[r])),
        flash_cd_secs: secs_left(now, c.flash_ready_at),
        spell_cd_secs: secs_left(now, c.spell_ready_at),
        respawn_secs: secs_to_respawn(now, c),
        nearest_landmark: landmark_name(game, u.pos),
    }
}

fn enemy_view(game: &Game, seat: Seat, ids: &TeamIds) -> EnemyChampionView {
    let u = game.champion(seat);
    let c = game.champion_state(seat);
    EnemyChampionView {
        seat,
        id: ids.view(u.id),
        champion: c.champ,
        pos: u.pos,
        hp: u.hp,
        max_hp: u.stats.max_hp,
        mana: u.mana,
        level: c.level,
        items: c.items,
        statuses: statuses(u, game.tick),
        nearest_landmark: landmark_name(game, u.pos),
    }
}

/// Minions, monsters, and wards; champions and structures have views of their own.
fn unit_view(u: &Unit, ids: &TeamIds) -> Option<UnitView> {
    let kind = match &u.kind {
        UnitKind::Minion(m) => UnitViewKind::Minion(m.kind, m.lane),
        UnitKind::Monster(m) => UnitViewKind::Monster(m.kind),
        UnitKind::Ward(w) => UnitViewKind::Ward(w.kind),
        UnitKind::Champion(_) | UnitKind::Structure(_) => return None,
    };
    Some(UnitView {
        id: ids.view(u.id),
        team: u.team,
        kind,
        pos: u.pos,
        hp: u.hp,
        max_hp: u.stats.max_hp,
    })
}

fn structure_view(game: &Game, u: &Unit, ids: &TeamIds) -> Option<StructureView> {
    let (UnitKind::Structure(s), Some(team)) = (&u.kind, u.team) else {
        return None;
    };
    Some(StructureView {
        id: ids.view(u.id),
        team,
        kind: s.kind,
        pos: u.pos,
        hp: u.hp,
        max_hp: u.stats.max_hp,
        alive: u.alive,
        vulnerable: structures::is_vulnerable(game, u.id),
        // A barracks respawns during tick `respawn_at`, like a champion.
        respawn_secs: s.respawn_at.map(|t| secs_left(game.tick, t + 1)),
    })
}

/// Both teams' tallies, and the Titan blessing of `team` only.
fn score_view(game: &Game, team: Team) -> ScoreView {
    let teams = Team::ALL.map(|t| {
        let s = &game.teams[t.index()];
        TeamScore {
            kills: s.kills,
            structures_destroyed: s.structures_destroyed,
            ember_stacks: s.ember_stacks,
        }
    });
    let blessing_ends = Seat::ALL
        .into_iter()
        .filter(|s| s.team() == team)
        .map(|s| game.champion(s))
        .filter(|u| u.alive)
        .flat_map(|u| &u.statuses)
        .filter(|s| matches!(s.kind, StatusKind::TitanBlessing(_)))
        .map(|s| s.expires_at)
        .max();
    ScoreView {
        teams,
        titan_blessing_secs: blessing_ends.map(|t| secs_left(game.tick, t)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::economy::respawn_secs;
    use crate::game::GameConfig;
    use crate::items::ItemId;
    use crate::map::TowerTier;
    use crate::obs_id::TeamIds;
    use crate::orders::{Action, CastTarget, Command, PingKind, Reject};
    use crate::stats::{DamageType, StatMods, hasted_cooldown};
    use crate::structures::structure_id;
    use crate::testkit::*;
    use crate::types::secs;
    use crate::unit::Status;
    use crate::vision;

    const BLUE: Seat = Seat(0);
    const RED: Seat = Seat(5);

    fn landmark(g: &Game, name: &str) -> Vec2 {
        g.map.landmark(name).unwrap().pos
    }

    fn item(id: ItemId) -> Option<ItemSlot> {
        Some(ItemSlot { id, count: 1 })
    }

    /// Ticks as seconds.
    fn as_secs(ticks: Tick) -> f32 {
        ticks as f32 / TICKS_PER_SEC as f32
    }

    fn champion_unit(g: &mut Game, seat: Seat) -> &mut Unit {
        let id = g.champion_id(seat);
        g.unit_mut(id).unwrap()
    }

    #[test]
    fn observation_hides_invisible_enemies() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        // Deep in Red's jungle, far from every Blue unit: a Red champion, a Red minion,
        // and a neutral monster. Beside Blue's champion: a Red stealth ward.
        let north = landmark(&g, "red north jungle");
        let east = landmark(&g, "red east jungle");
        place(&mut g, RED, north);
        spawn_dummy(&mut g, Some(Team::Red), east, 100.0);
        spawn_monster(&mut g, east + Vec2::new(200.0, 0.0), 100.0);
        spawn_ward(&mut g, RED, WardKind::Stealth, p + Vec2::new(300.0, 0.0));
        let obs = g.observe(BLUE, 0);
        assert!(obs.enemies.is_empty(), "{:?}", obs.enemies);
        assert!(obs.units.is_empty(), "{:?}", obs.units);
    }

    #[test]
    fn observation_shows_visible_enemy() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        place(&mut g, RED, p + Vec2::new(400.0, 0.0));
        let mut items = [None; 6];
        items[0] = item(ItemId::IronBlade);
        items[2] = item(ItemId::Boots);
        let blessing = StatusKind::TitanBlessing(StatMods::default());
        let now = g.tick;
        let red = champion_unit(&mut g, RED);
        red.champion_mut().unwrap().items = items;
        red.statuses = vec![
            Status {
                kind: StatusKind::Slow(0.3),
                expires_at: now + secs(2.0),
                source: Some(UnitId(0)),
            },
            Status {
                kind: blessing,
                expires_at: now + secs(100.0),
                source: None,
            },
        ];
        let minion = spawn_minion(
            &mut g,
            Some(Team::Red),
            MinionKind::Caster,
            p + Vec2::new(0.0, 400.0),
            300.0,
        );
        let sentry = spawn_ward(&mut g, RED, WardKind::Sentry, p + Vec2::new(-400.0, 0.0));
        let own_ward = spawn_ward(&mut g, BLUE, WardKind::Stealth, p + Vec2::new(0.0, -400.0));

        let obs = g.observe(BLUE, 0);
        let u = g.champion(RED);
        let [e] = obs.enemies.as_slice() else {
            panic!("{:?}", obs.enemies);
        };
        let blue_id = TeamIds::new(&g, Team::Blue).view(u.id);
        assert_eq!(
            (e.seat, e.id, e.champion, e.pos, e.level),
            (RED, blue_id, ChampionKind::Gravel, u.pos, 1)
        );
        assert_eq!((e.hp, e.max_hp, e.mana), (u.hp, u.stats.max_hp, u.mana));
        assert_eq!(e.items, items);
        assert_eq!(
            e.statuses,
            [
                StatusView {
                    kind: StatusKind::Slow(0.3),
                    secs_left: 2.0
                },
                StatusView {
                    kind: blessing,
                    secs_left: 100.0
                },
            ]
        );
        assert_eq!(
            e.nearest_landmark,
            g.map.nearest_landmark(u.pos).unwrap().name
        );

        let kinds: Vec<(UnitId, Option<Team>, UnitViewKind)> =
            obs.units.iter().map(|v| (v.id, v.team, v.kind)).collect();
        let ids = TeamIds::new(&g, Team::Blue);
        let mut expected = [
            (
                ids.view(minion),
                Some(Team::Red),
                UnitViewKind::Minion(MinionKind::Caster, Lane::Mid),
            ),
            (
                ids.view(sentry),
                Some(Team::Red),
                UnitViewKind::Ward(WardKind::Sentry),
            ),
            (
                ids.view(own_ward),
                Some(Team::Blue),
                UnitViewKind::Ward(WardKind::Stealth),
            ),
        ];
        expected.sort_by_key(|e| e.0);
        assert_eq!(kinds, expected, "in observed id order");
        let m = g.unit(minion).unwrap();
        let v = obs.units.iter().find(|v| v.id == ids.view(minion)).unwrap();
        assert_eq!((v.pos, v.hp, v.max_hp), (m.pos, 300.0, 300.0));
    }

    #[test]
    fn allies_have_no_order_field() {
        let mut g = sandbox();
        g.issue(
            Seat(1),
            Command::Order(StandingOrder::MoveTo(open_point(0))),
        )
        .unwrap();
        let now = g.tick;
        let thorn = champion_unit(&mut g, Seat(1)).champion_mut().unwrap();
        thorn.ranks[Slot::R.index()] = 1;
        thorn.ready_at[Slot::R.index()] = now + secs(30.0);
        thorn.flash_ready_at = now + secs(100.0);
        thorn.items[1] = item(ItemId::Boots);

        let obs = g.observe(BLUE, 0);
        let seats: Vec<Seat> = obs.allies.iter().map(|a| a.seat).collect();
        assert_eq!(seats, [Seat(1), Seat(2), Seat(3), Seat(4)]);
        // Exhaustive on purpose: an order or notes field on AllyView breaks this pattern.
        let AllyView {
            seat,
            id,
            champion,
            pos,
            hp,
            max_hp,
            mana,
            level,
            items,
            r_cd_secs,
            flash_cd_secs,
            spell_cd_secs,
            respawn_secs,
            nearest_landmark,
        } = obs.allies[0].clone();
        let u = g.champion(Seat(1));
        let blue_id = TeamIds::new(&g, Team::Blue).view(u.id);
        assert_eq!(
            (seat, id, champion, pos, level),
            (Seat(1), blue_id, ChampionKind::Thorn, u.pos, 1)
        );
        assert_eq!((hp, max_hp, mana), (u.hp, u.stats.max_hp, u.mana));
        assert_eq!(items, [None, item(ItemId::Boots), None, None, None, None]);
        assert_eq!(
            (r_cd_secs, flash_cd_secs, spell_cd_secs, respawn_secs),
            (Some(30.0), 100.0, 0.0, None)
        );
        assert_eq!(nearest_landmark, "blue fountain");
        // R not learned yet.
        assert_eq!(obs.allies[1].r_cd_secs, None);
    }

    #[test]
    fn structures_and_objectives_always_present() {
        let mut g = Game::new(GameConfig {
            spawn_waves: false,
            spawn_jungle: false,
            ..GameConfig::default()
        });
        let jb = g.balance().jungle.clone();
        // Every champion is in its fountain: Blue sees nothing of Red's.
        let obs = g.observe(BLUE, 0);
        assert_eq!(obs.structures.len(), 30);
        for (s, spec) in obs.structures.iter().zip(&g.map.structures) {
            assert_eq!((s.team, s.kind, s.pos), (spec.team, spec.kind, spec.pos));
            assert!(s.alive && s.hp == s.max_hp && s.max_hp > 0.0);
            let outer = matches!(
                s.kind,
                StructureKind::Tower {
                    tier: TowerTier::Outer,
                    ..
                }
            );
            assert_eq!(s.vulnerable, outer, "{:?}", s.kind);
            assert_eq!(s.respawn_secs, None);
        }
        let ember = |alive, respawn_secs| ObjectiveView {
            objective: Objective::Ember,
            alive,
            respawn_secs,
        };
        let titan = ObjectiveView {
            objective: Objective::Titan,
            alive: false,
            respawn_secs: Some(jb.titan_first_spawn_secs),
        };
        assert_eq!(
            obs.objectives,
            [ember(false, Some(jb.ember_first_spawn_secs)), titan]
        );

        // Out of Blue's sight, Red's top lane falls to its barracks, and Red kills Ember.
        let red_top = |tier| StructureKind::Tower {
            lane: Lane::Top,
            tier,
        };
        let kinds = [
            red_top(TowerTier::Outer),
            red_top(TowerTier::Inner),
            red_top(TowerTier::Base),
            StructureKind::Barracks { lane: Lane::Top },
        ];
        for kind in kinds {
            let id = structure_id(&g, Team::Red, kind).unwrap();
            g.apply_damage(id, 1e6, DamageType::True, None);
            g.tick();
        }
        let barracks_respawn = g.balance().structures.barracks_respawn_secs;
        let barracks_id =
            TeamIds::new(&g, Team::Blue).view(structure_id(&g, Team::Red, kinds[3]).unwrap());
        let barracks = |obs: &SeatObservation| {
            let s = obs.structures.iter().find(|s| s.id == barracks_id);
            s.unwrap().respawn_secs
        };
        assert_eq!(barracks(&g.observe(BLUE, 0)), Some(barracks_respawn));
        g.jungle.objective_spawn_at[Objective::Ember as usize] = None;
        let ember_id = jungle::spawn_objective(&mut g, Objective::Ember);
        vision::vision_phase(&mut g);
        let obs = g.observe(BLUE, 0);
        assert_eq!(obs.objectives[0], ember(true, None));
        assert!(obs.units.is_empty(), "the Ember unit itself is in fog");

        let red_jungler = g.champion_id(Seat(6));
        g.apply_damage(ember_id, 1e6, DamageType::True, Some(red_jungler));
        g.tick();
        let obs = g.observe(BLUE, 0);
        assert_eq!(obs.objectives[0], ember(false, Some(jb.ember_respawn_secs)));
        for s in &obs.structures {
            let down = s.team == Team::Red && kinds.contains(&s.kind);
            assert_eq!(s.alive, !down, "{:?}", s.kind);
            assert!(!(down && s.vulnerable), "{:?}", s.kind);
        }
        // One tick later.
        assert_eq!(barracks(&obs), Some(barracks_respawn - as_secs(1)));
        let timers = obs.structures.iter().filter(|s| s.respawn_secs.is_some());
        assert_eq!(timers.count(), 1);
        assert_eq!(obs.score.teams[Team::Blue.index()].structures_destroyed, 4);
        assert_eq!(obs.score.teams[Team::Red.index()].ember_stacks, 1);
    }

    #[test]
    fn announcements_filtered_by_since() {
        let mut g = sandbox();
        g.advance(10);
        let (killer, victim) = (g.champion_id(BLUE), g.champion_id(RED));
        g.apply_damage(victim, 1e6, DamageType::True, Some(killer));
        let t = g.tick;
        g.tick();
        g.advance(5);
        let kill = vec![(
            t,
            Event::ChampionKilled {
                victim: RED,
                killer: Some(BLUE),
                assists: vec![],
            },
        )];
        // Both teams hear it.
        for seat in [Seat(3), Seat(8)] {
            assert_eq!(g.observe(seat, 0).announcements, kill);
            assert_eq!(g.observe(seat, t).announcements, kill);
            assert!(g.observe(seat, t + 1).announcements.is_empty());
        }
    }

    #[test]
    fn pings_team_only() {
        let mut g = sandbox();
        let ping = |pos, kind| Command::Act(Action::Ping { pos, kind });
        let (a, b, c) = (open_point(0), open_point(1), open_point(2));
        g.issue(Seat(1), ping(a, PingKind::Danger)).unwrap();
        g.issue(Seat(6), ping(b, PingKind::Assist)).unwrap();
        g.advance(3);
        let later = g.tick;
        g.issue(Seat(2), ping(c, PingKind::OnMyWay)).unwrap();
        let seen = |seat, since| -> Vec<(Seat, Vec2, PingKind)> {
            let pings = g.observe(seat, since).pings;
            pings.iter().map(|p| (p.seat, p.pos, p.kind)).collect()
        };
        assert_eq!(
            seen(BLUE, 0),
            [
                (Seat(1), a, PingKind::Danger),
                (Seat(2), c, PingKind::OnMyWay)
            ]
        );
        assert_eq!(seen(BLUE, later), [(Seat(2), c, PingKind::OnMyWay)]);
        assert_eq!(seen(RED, 0), [(Seat(6), b, PingKind::Assist)]);
        assert!(seen(RED, later).is_empty());
    }

    #[test]
    fn self_view_cooldowns_in_seconds() {
        let mut g = sandbox();
        let vesper = Seat(2);
        let p = open_point(0);
        place(&mut g, vesper, p);
        learn_all(&mut g, vesper);
        let target = CastTarget::Point(p + Vec2::new(500.0, 0.0));
        issue_cast(&mut g, vesper, Slot::Q, target).unwrap();
        g.issue(vesper, Command::Act(Action::Heal)).unwrap();
        let flash_to = p + Vec2::new(0.0, 300.0);
        g.issue(vesper, Command::Act(Action::Flash(flash_to)))
            .unwrap();
        let b = g.balance().clone();
        let q = &b.champion(ChampionKind::Vesper).abilities[Slot::Q.index()];
        let haste = g.champion(vesper).stats.ability_haste;
        let q_cd = as_secs(secs(hasted_cooldown(q.cooldown[0], haste)));

        let me = g.observe(vesper, 0).me;
        assert_eq!(me.ranks, [1; 4]);
        assert_eq!(me.cooldowns_secs, [q_cd, 0.0, 0.0, 0.0]);
        assert_eq!(me.spell_cd_secs, b.summoners.heal_cooldown_secs);
        assert_eq!(me.flash_cd_secs, b.summoners.flash_cooldown_secs);
        run_secs(&mut g, 1.0);
        let me = g.observe(vesper, 0).me;
        assert_close(me.cooldowns_secs[Slot::Q.index()], q_cd - 1.0);
        assert_close(me.spell_cd_secs, b.summoners.heal_cooldown_secs - 1.0);
        assert_close(me.flash_cd_secs, b.summoners.flash_cooldown_secs - 1.0);
        run_secs(&mut g, q_cd);
        assert_eq!(g.observe(vesper, 0).me.cooldowns_secs, [0.0; 4]);
    }

    #[test]
    fn self_view_recall_and_respawn_in_seconds() {
        let mut g = sandbox();
        place(&mut g, BLUE, open_point(0));
        let b = g.balance().clone();
        g.issue(BLUE, Command::Act(Action::Recall)).unwrap();
        let me = g.observe(BLUE, 0).me;
        assert_eq!(me.recall_secs_left, Some(b.controller.recall_secs));
        run_secs(&mut g, 1.0);
        let me = g.observe(BLUE, 0).me;
        assert_close(me.recall_secs_left.unwrap(), b.controller.recall_secs - 1.0);
        assert_eq!(me.respawn_secs, None);

        let id = g.champion_id(BLUE);
        let (now, died_at) = (g.tick, g.game_secs());
        g.unit_mut(id).unwrap().statuses.push(Status {
            kind: StatusKind::Slow(0.5),
            expires_at: now + secs(60.0),
            source: None,
        });
        g.apply_damage(id, 1e6, DamageType::True, None);
        g.tick();
        let wait = as_secs(secs(respawn_secs(&b.economy, 1, died_at)));
        let me = g.observe(BLUE, 0).me;
        assert_eq!(me.recall_secs_left, None);
        assert_eq!(me.respawn_secs, Some(wait));
        assert!(me.statuses.is_empty(), "the dead have no statuses");
        assert_eq!(g.observe(Seat(1), 0).allies[0].respawn_secs, Some(wait));
        // Back exactly when the timer says.
        g.advance(secs(wait) - 1);
        assert_eq!(g.observe(BLUE, 0).me.respawn_secs, Some(as_secs(1)));
        g.tick();
        assert!(g.champion(BLUE).alive);
        assert_eq!(g.observe(BLUE, 0).me.respawn_secs, None);
    }

    #[test]
    fn nearest_landmark_in_fountain_is_fountain() {
        let g = sandbox();
        for seat in Seat::ALL {
            let fountain = match seat.team() {
                Team::Blue => "blue fountain",
                Team::Red => "red fountain",
            };
            assert_eq!(g.observe(seat, 0).me.nearest_landmark, fountain, "{seat:?}");
        }
    }

    #[test]
    fn titan_blessing_shown_to_own_team_only() {
        let mut g = sandbox();
        let expires_at = g.tick + secs(180.0);
        champion_unit(&mut g, Seat(3)).statuses.push(Status {
            kind: StatusKind::TitanBlessing(StatMods::default()),
            expires_at,
            source: None,
        });
        assert_eq!(g.observe(BLUE, 0).score.titan_blessing_secs, Some(180.0));
        assert_eq!(g.observe(RED, 0).score.titan_blessing_secs, None);
    }

    /// A full game with Red's jungler kept out of Blue's sight at `pos`, with `hp` and
    /// `items`, and, if `ward`, a stealth ward Red's support places by its fountain at
    /// the start.
    fn game_with_hidden_red(pos: Vec2, hp: f32, items: [Option<ItemSlot>; 6], ward: bool) -> Game {
        let mut g = Game::new(GameConfig::default());
        place(&mut g, Seat(6), pos);
        let red = champion_unit(&mut g, Seat(6));
        red.hp = hp;
        red.champion_mut().unwrap().items = items;
        if ward {
            let pos = g.champion(Seat(9)).pos + Vec2::new(-300.0, -300.0);
            let kind = WardKind::Stealth;
            g.issue(Seat(9), Command::Act(Action::PlaceWard { pos, kind }))
                .unwrap();
        }
        g
    }

    /// The internal id of the first minion of `team`'s first wave.
    fn first_minion(g: &Game, team: Team) -> UnitId {
        let minion = |u: &&Unit| u.team == Some(team) && matches!(u.kind, UnitKind::Minion(_));
        g.units.iter().find(minion).unwrap().id
    }

    /// Blue observes alike every game second for 100 s.
    #[test]
    fn fogged_enemy_leaves_observation_unchanged() {
        let probe = sandbox();
        let north = landmark(&probe, "red north jungle");
        let mut a = game_with_hidden_red(north, 600.0, [None; 6], false);
        let mut items = [None; 6];
        items[0] = item(ItemId::Warcleaver);
        items[1] = item(ItemId::Boots);
        let east = landmark(&probe, "red east jungle");
        let mut b = game_with_hidden_red(east, 200.0, items, true);
        for second in 0..=100 {
            if second > 0 {
                run_secs(&mut a, 1.0);
                run_secs(&mut b, 1.0);
            }
            for g in [&a, &b] {
                assert!(!vision::is_visible(g, Team::Blue, g.champion_id(Seat(6))));
            }
            for seat in [Seat(0), Seat(1), Seat(2), Seat(3), Seat(4)] {
                let at = format!("{second} s, {seat:?}");
                assert_eq!(a.observe(seat, 0), b.observe(seat, 0), "{at}");
            }
        }
        assert_ne!(a.observe(Seat(6), 0).me, b.observe(Seat(6), 0).me);
        assert_ne!(
            first_minion(&a, Team::Blue),
            first_minion(&b, Team::Blue),
            "Red's hidden ward shifted the internal ids of Blue's own minions"
        );
        let obs = a.observe(BLUE, 0);
        assert!(
            obs.units.iter().any(|u| u.team == Some(Team::Red)),
            "Blue sees some of Red's minions, so the comparison covers enemy units"
        );
    }

    #[test]
    #[should_panic]
    fn observe_panics_for_a_seat_out_of_range() {
        sandbox().observe(Seat(10), 0);
    }

    #[test]
    fn teams_see_different_ids_for_the_same_unit() {
        let g = sandbox();
        let (blue, red) = (g.observe(BLUE, 0), g.observe(RED, 0));
        for (b, r) in blue.structures.iter().zip(&red.structures) {
            assert_eq!((b.team, b.kind), (r.team, r.kind));
            assert_ne!(b.id, r.id, "{:?} {:?}", b.team, b.kind);
        }
        let mut ids: Vec<UnitId> = blue.structures.iter().map(|s| s.id).collect();
        ids.extend(blue.allies.iter().map(|a| a.id));
        ids.push(blue.me.id);
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 35, "distinct");
    }

    #[test]
    fn observed_ids_are_stable_and_distinct() {
        let mut g = waves_only();
        run_secs(&mut g, 50.0);
        let first = g.observe(BLUE, 0).units;
        assert!(!first.is_empty());
        run_secs(&mut g, 5.0);
        let later = g.observe(BLUE, 0).units;
        for u in &first {
            let same = later.iter().find(|l| l.id == u.id).unwrap();
            assert_eq!((same.team, same.kind), (u.team, u.kind));
            assert_ne!(same.pos, u.pos, "the minion walked on");
        }
        // Red minions, which Blue first sees in a vision phase, get ids of their own.
        let sees_red = |g: &Game| {
            g.observe(BLUE, 0)
                .units
                .iter()
                .any(|u| u.team == Some(Team::Red))
        };
        while !sees_red(&g) && g.game_secs() < 120.0 {
            run_secs(&mut g, 1.0);
        }
        let obs = g.observe(BLUE, 0);
        assert!(sees_red(&g));
        let mut ids: Vec<UnitId> = obs.units.iter().map(|u| u.id).collect();
        ids.extend(obs.structures.iter().map(|s| s.id));
        ids.extend(obs.allies.iter().map(|a| a.id));
        ids.extend(obs.enemies.iter().map(|e| e.id));
        ids.push(obs.me.id);
        let all = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all, "distinct");
    }

    fn waves_only() -> Game {
        Game::new(GameConfig {
            spawn_jungle: false,
            spawn_objectives: false,
            ..GameConfig::default()
        })
    }

    /// Blue's Thorn beside a visible Red minion, all abilities learned; returns the
    /// minion's internal id and Blue's observed id for it.
    fn thorn_beside_red_minion() -> (Game, UnitId, UnitId) {
        let mut g = sandbox();
        let p = open_point(0);
        let thorn = Seat(1);
        place(&mut g, thorn, p);
        hold_fire(&mut g, thorn);
        learn_all(&mut g, thorn);
        let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(300.0, 0.0), 2000.0);
        let seen = g.observe(thorn, 0).units;
        let [v] = seen.as_slice() else {
            panic!("{seen:?}");
        };
        (g, d, v.id)
    }

    #[test]
    fn issue_observed_targets_by_observed_id() {
        let (mut g, d, seen) = thorn_beside_red_minion();
        let thorn = Seat(1);
        let attack = StandingOrder::AttackUnit {
            target: seen,
            cast: vec![],
        };
        g.issue_observed(thorn, Command::Order(attack.clone()))
            .unwrap();
        let internal = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        assert_eq!(g.champion_state(thorn).order, internal);
        assert_eq!(
            g.observe(thorn, 0).me.order,
            attack,
            "shown with the observed id"
        );
        let lunge = Action::Cast {
            slot: Slot::Q,
            target: CastTarget::Unit(seen),
        };
        g.issue_observed(thorn, Command::Act(lunge)).unwrap();
        assert!(g.champion_state(thorn).ready_at[Slot::Q.index()] > g.tick);
        g.issue_observed(thorn, Command::Act(Action::Smite(seen)))
            .unwrap();
        assert!(g.champion_state(thorn).spell_ready_at > g.tick);
    }

    #[test]
    fn issue_observed_unknown_or_hidden_id_rejects_not_visible() {
        let (mut g, d, seen) = thorn_beside_red_minion();
        let thorn = Seat(1);
        let commands = |id| {
            [
                Command::Order(StandingOrder::AttackUnit {
                    target: id,
                    cast: vec![],
                }),
                Command::Act(Action::Cast {
                    slot: Slot::Q,
                    target: CastTarget::Unit(id),
                }),
                Command::Act(Action::Smite(id)),
            ]
        };
        let random = UnitId(0x9E37_79B9);
        assert_ne!(random, seen);
        // The internal id is no observed id either.
        for id in [random, d] {
            for cmd in commands(id) {
                assert_eq!(
                    g.issue_observed(thorn, cmd.clone()),
                    Err(Reject::NotVisible),
                    "{cmd:?}"
                );
            }
        }
        // Once the minion is out of sight, its observed id answers the same.
        g.unit_mut(d).unwrap().pos = landmark(&g, "red north jungle");
        vision::vision_phase(&mut g);
        for cmd in commands(seen) {
            assert_eq!(
                g.issue_observed(thorn, cmd.clone()),
                Err(Reject::NotVisible),
                "{cmd:?}"
            );
        }
    }

    /// Blue's Gravel attacking a Red minion that then slips into fog, far beyond
    /// experience range of every Blue champion.
    fn chasing_a_hidden_target() -> (Game, UnitId) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        hold_fire(&mut g, BLUE);
        let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(600.0, 0.0), 1000.0);
        let attack = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        g.issue(BLUE, Command::Order(attack)).unwrap();
        g.tick();
        g.unit_mut(d).unwrap().pos = landmark(&g, "red north jungle");
        vision::vision_phase(&mut g);
        (g, d)
    }

    #[test]
    fn fogged_attack_target_dying_changes_nothing_until_the_timer() {
        let (mut alive, _) = chasing_a_hidden_target();
        let (mut dead, d) = chasing_a_hidden_target();
        dead.apply_damage(d, 1e6, DamageType::True, None);
        let lose = secs(alive.balance().vision.lose_target_secs);
        let mut ended = None;
        for _ in 0..lose + 5 {
            alive.tick();
            dead.tick();
            let obs = alive.observe(BLUE, 0);
            assert_eq!(obs, dead.observe(BLUE, 0), "tick {}", alive.tick);
            if ended.is_none() && obs.me.order == StandingOrder::Hold {
                ended = Some(alive.tick);
            }
        }
        assert!(dead.unit(d).is_none(), "the minion died and was removed");
        // Last seen during tick 0, before the minion was moved; the timer ends the
        // order during tick `lose`.
        assert_eq!(ended, Some(lose + 1));
    }

    /// Blue's Gravel attacking a Red minion in sight that leaves Blue's sight during
    /// the next tick: moved into fog after a tick, before the vision phase notices.
    fn target_about_to_leave_sight() -> (Game, UnitId) {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, BLUE, p);
        hold_fire(&mut g, BLUE);
        let d = spawn_dummy(&mut g, Some(Team::Red), p + Vec2::new(600.0, 0.0), 1000.0);
        let attack = StandingOrder::AttackUnit {
            target: d,
            cast: vec![],
        };
        g.issue(BLUE, Command::Order(attack)).unwrap();
        g.tick();
        g.unit_mut(d).unwrap().pos = landmark(&g, "red north jungle");
        (g, d)
    }

    #[test]
    fn target_dying_as_it_leaves_sight_changes_nothing_until_the_timer() {
        let (mut alive, _) = target_about_to_leave_sight();
        let (mut dead, d) = target_about_to_leave_sight();
        // It dies in the tick it leaves sight, where Blue does not see it go.
        dead.apply_damage(d, 1e6, DamageType::True, None);
        let last_seen = alive.tick;
        let lose = secs(alive.balance().vision.lose_target_secs);
        let mut ended = None;
        for _ in 0..lose + 5 {
            alive.tick();
            dead.tick();
            let obs = alive.observe(BLUE, 0);
            assert_eq!(obs, dead.observe(BLUE, 0), "tick {}", alive.tick);
            if ended.is_none() && obs.me.order == StandingOrder::Hold {
                ended = Some(alive.tick);
            }
        }
        assert!(dead.unit(d).is_none(), "the minion died and was removed");
        // Last seen as tick 1 began; the timer ends the order during tick 1 + `lose`.
        assert_eq!(ended, Some(last_seen + lose + 1));
    }

    /// Where Red's first mid wave is 50 s in, before Blue sees it.
    fn red_mid_wave(g: &Game) -> Vec<&Unit> {
        let mid = |u: &&Unit| matches!(&u.kind, UnitKind::Minion(m) if m.lane == Lane::Mid);
        let red = |u: &&Unit| u.team == Some(Team::Red);
        g.units.iter().filter(red).filter(mid).collect()
    }

    #[test]
    fn units_first_seen_together_are_numbered_by_what_is_seen() {
        let mut probe = waves_only();
        run_secs(&mut probe, 50.0);
        let wave = red_mid_wave(&probe);
        let centre = wave.iter().fold(Vec2::ZERO, |s, u| s + u.pos) * (1.0 / wave.len() as f32);
        let ward_at = probe
            .map
            .grid
            .nearest_walkable(centre + Vec2::new(250.0, -250.0));
        let blue_at = probe
            .map
            .grid
            .nearest_walkable(centre + Vec2::new(-450.0, -450.0));
        // Red's sentry ward goes down in fog before or after the wave spawns at 45 s.
        let world = |ward_first: bool| {
            let mut g = waves_only();
            run_secs(&mut g, 40.0);
            let mut ward = None;
            if ward_first {
                ward = Some(spawn_ward(&mut g, Seat(9), WardKind::Sentry, ward_at));
            }
            run_secs(&mut g, 10.0);
            if !ward_first {
                ward = Some(spawn_ward(&mut g, Seat(9), WardKind::Sentry, ward_at));
            }
            let red_units = |g: &Game| {
                g.observe(BLUE, 0)
                    .units
                    .iter()
                    .filter(|u| u.team == Some(Team::Red))
                    .count()
            };
            assert_eq!(red_units(&g), 0);
            // Blue comes into sight of the ward and the wave in one vision phase.
            place(&mut g, BLUE, blue_at);
            assert_eq!(
                red_units(&g),
                1 + red_mid_wave(&g).len(),
                "sees the ward and the wave"
            );
            (g, ward.unwrap())
        };
        let ((mut a, ward_a), (mut b, ward_b)) = (world(true), world(false));
        assert!(red_mid_wave(&a).iter().all(|u| u.id > ward_a));
        assert!(red_mid_wave(&b).iter().all(|u| u.id < ward_b));
        for _ in 0..secs(1.0) {
            assert_eq!(a.observe(BLUE, 0), b.observe(BLUE, 0), "tick {}", a.tick);
            a.tick();
            b.tick();
        }
    }

    #[test]
    fn hidden_same_tick_camp_kill_changes_no_blue_observation() {
        let p = open_point(0);
        // Two Red champions kill a Red camp in fog in the same tick, or one does alone.
        let world = |both: bool| {
            let mut g = sandbox();
            let camp = g.map.camps.iter().find(|c| c.side == Team::Red).unwrap().id;
            let monsters = jungle::spawn_camp(&mut g, camp);
            let at = g.map.camps[camp.0 as usize].pos;
            let red: &[Seat] = if both {
                &[Seat(6), Seat(7)]
            } else {
                &[Seat(6)]
            };
            for &seat in &[Seat(6), Seat(7)] {
                place(&mut g, seat, at);
                hold_fire(&mut g, seat);
            }
            for (k, seat) in [Seat(0), Seat(1)].into_iter().enumerate() {
                place(&mut g, seat, p + Vec2::new(0.0, 100.0 * k as f32));
                hold_fire(&mut g, seat);
            }
            for &m in &monsters {
                assert!(!vision::is_visible(&g, Team::Blue, m));
                for &seat in red {
                    let source = g.champion_id(seat);
                    g.apply_damage(m, 1e6, DamageType::True, Some(source));
                }
            }
            g.tick();
            assert!(monsters.iter().all(|&m| g.unit(m).is_none_or(|u| !u.alive)));
            g
        };
        let (mut a, mut b) = (world(true), world(false));
        for second in 1..=60 {
            for g in [&mut a, &mut b] {
                if second % 10 == 5 {
                    // Both Blue champions land a lethal hit on a minion in the same tick.
                    let d = spawn_dummy(g, Some(Team::Red), p + Vec2::new(150.0, 50.0), 100.0);
                    for seat in [Seat(0), Seat(1)] {
                        let source = g.champion_id(seat);
                        g.apply_damage(d, 1e6, DamageType::True, Some(source));
                    }
                }
                run_secs(g, 1.0);
            }
            for seat in Seat::ALL.into_iter().filter(|s| s.team() == Team::Blue) {
                assert_eq!(
                    a.observe(seat, 0),
                    b.observe(seat, 0),
                    "{second} s, {seat:?}"
                );
            }
        }
    }
}
