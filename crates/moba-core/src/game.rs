use crate::abilities::{PendingCast, PendingSummoner};
use crate::balance::Balance;
use crate::champions;
use crate::combat::{self, Hit, Projectile};
use crate::controller;
use crate::economy;
use crate::effects::{self, Zone};
use crate::events::Event;
use crate::items;
use crate::jungle::{self, JungleState};
use crate::map::MapData;
use crate::math::Vec2;
use crate::minions;
use crate::obs_id::Sightings;
use crate::orders::PingKind;
use crate::stats::{DamageType, StatMods, Stats, effective_stats};
use crate::structures;
use crate::ties;
use crate::types::{DT, Seat, TICKS_PER_SEC, Team, Tick, UnitId};
use crate::unit::{AttackState, ChampionState, StatusKind, StructureState, Unit, UnitKind};
use crate::vision;
use std::sync::Arc;

/// Offsets of each role's spawn point (in `Role::ALL` order) from its team's fountain.
/// They run along the anti-diagonal direction, which `mirror` leaves unchanged, so
/// both teams' spawns are mirror images.
const SPAWN_OFFSETS: [(f32, f32); 5] = [
    (-140.0, 140.0),
    (-70.0, 70.0),
    (0.0, 0.0),
    (70.0, -70.0),
    (140.0, -140.0),
];

#[derive(Clone, Debug)]
pub struct GameConfig {
    pub seed: u64,
    pub max_game_secs: u32,
    /// Direct player controls, with no autonomous champion strategy.
    pub player_controls: bool,
    pub spawn_waves: bool,
    pub spawn_jungle: bool,
    pub spawn_objectives: bool,
    pub balance: Arc<Balance>,
}

impl Default for GameConfig {
    fn default() -> GameConfig {
        GameConfig {
            seed: 0,
            max_game_secs: 2400,
            player_controls: false,
            spawn_waves: true,
            spawn_jungle: true,
            spawn_objectives: true,
            balance: Arc::new(Balance::default()),
        }
    }
}

impl GameConfig {
    /// Use the same wave timing for screen controllers in drills and full games.
    pub fn player_match() -> Self {
        Self {
            player_controls: true,
            balance: Arc::new(Balance::player_match()),
            ..Self::default()
        }
    }

    /// No minion waves, jungle camps, or epic objectives.
    pub fn sandbox(seed: u64) -> GameConfig {
        GameConfig {
            seed,
            spawn_waves: false,
            spawn_jungle: false,
            spawn_objectives: false,
            ..GameConfig::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    CoreDestroyed,
    TimeCap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// `None` is a draw.
    pub winner: Option<Team>,
    pub reason: EndReason,
    /// `Game::tick` once the deciding tick has completed.
    pub tick: Tick,
}

/// Per-team totals; the time-cap tiebreak reads `structures_destroyed` and `gold_earned`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TeamStats {
    pub gold_earned: f32,
    /// Enemy structures this team has destroyed.
    pub structures_destroyed: u32,
    pub kills: u32,
    pub ember_stacks: u8,
}

/// A map marker a champion placed for its teammates (spec section 7.2).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ping {
    pub seat: Seat,
    pub pos: Vec2,
    pub kind: PingKind,
    pub tick: Tick,
}

#[derive(Clone, Debug)]
pub struct Game {
    pub(crate) drill: Option<crate::practice::Drill>,
    pub(crate) history: [crate::presentation::History; 2],
    pub tick: Tick,
    /// Its `seed` must not change after `Game::new`, which keys ties by it.
    pub config: GameConfig,
    pub map: Arc<MapData>,
    /// Sorted by ascending id.
    pub units: Vec<Unit>,
    pub projectiles: Vec<Projectile>,
    pub zones: Vec<Zone>,
    pub events: Vec<(Tick, Event)>,
    /// Every ping so far, in the order placed.
    pub pings: Vec<Ping>,
    pub outcome: Option<Outcome>,
    /// Indexed by `Team::index()`.
    pub teams: [TeamStats; 2],
    /// Camp and epic objective spawn timers.
    pub jungle: JungleState,
    pub(crate) next_id: u32,
    /// Indexed by seat.
    pub(crate) champion_ids: [UnitId; 10],
    /// Minion-only kills held until the end of the next combat batch (50 ms).
    pub(crate) minion_death_grace: Vec<UnitId>,
    /// Lethal hits since the last death phase: (victim, source of the killing blow).
    pub(crate) killing_blows: Vec<(UnitId, Option<UnitId>)>,
    /// Casts paid for since the last tick, in the order they were issued.
    pub(crate) casts: Vec<PendingCast>,
    /// Summoner spells paid for since the last tick, in the order they were issued.
    pub(crate) summoners: Vec<PendingSummoner>,
    /// Hits that land in this tick's combat phase (dash strikes, instant hits of casts).
    pub(crate) pending_hits: Vec<Hit>,
    /// The units each team has seen, for its observed ids; indexed by `Team::index()`.
    pub(crate) sightings: [Sightings; 2],
    /// Each team's vision sources as the last vision phase found them.
    pub(crate) vision_sources: [Vec<vision::Source>; 2],
    /// Per team, the units of others it saw go in the tick of the last vision phase
    /// (died, or a ward that expired): in its sight as that tick began, and where its
    /// vision reached them at the end of it. One that left its sight first is not here.
    /// Wards replaced since then by their owners' new wards join it while in its sight
    /// (see `vision::place_ward`). Sorted by id.
    pub(crate) seen_going: [Vec<UnitId>; 2],
    /// The key every tie draws from (`ties::tie_key`), derived once in `Game::new`
    /// rather than on every tie. Ties are keyed by the seed at construction:
    /// `config.seed` must not change after `Game::new`, or the state hash would show
    /// a seed the ties no longer follow.
    pub(crate) tie_key: u64,
}

impl Game {
    /// A new match on the standard map: the 30 structures, then the 10 champions
    /// in their fountains, in seat order.
    pub fn new(config: GameConfig) -> Game {
        let map = MapData::standard();
        let mut g = Game {
            drill: None,
            history: Default::default(),
            tick: 0,
            jungle: JungleState::new(&config, map.camps.len()),
            tie_key: ties::tie_key(config.seed),
            config,
            map,
            units: Vec::new(),
            projectiles: Vec::new(),
            zones: Vec::new(),
            events: Vec::new(),
            pings: Vec::new(),
            outcome: None,
            teams: [TeamStats::default(), TeamStats::default()],
            next_id: 0,
            champion_ids: [UnitId(0); 10],
            minion_death_grace: Vec::new(),
            killing_blows: Vec::new(),
            casts: Vec::new(),
            summoners: Vec::new(),
            pending_hits: Vec::new(),
            sightings: Default::default(),
            vision_sources: Default::default(),
            seen_going: Default::default(),
        };
        let balance = Arc::clone(&g.config.balance);
        let map = Arc::clone(&g.map);
        for spec in &map.structures {
            let state = StructureState {
                kind: spec.kind,
                respawn_at: None,
                ramp: 0,
                last_target: None,
            };
            g.spawn_unit(
                Some(spec.team),
                UnitKind::Structure(state),
                spec.pos,
                balance.combat.structure_radius(spec.kind),
                balance.structures.stats(spec.kind),
            );
        }
        for seat in Seat::ALL {
            let mut state = ChampionState::new(seat);
            state.gold = balance.economy.starting_gold;
            state.skill_points = 1;
            state.ward_charges = balance.vision.ward_charges;
            let base = balance.champion(state.champ).stats_at(state.level);
            g.champion_ids[seat.0 as usize] = g.spawn_unit(
                Some(seat.team()),
                UnitKind::Champion(Box::new(state)),
                spawn_point(&map, seat),
                balance.combat.champion_radius,
                base,
            );
        }
        vision::vision_phase(&mut g);
        g
    }

    pub fn balance(&self) -> &Balance {
        &self.config.balance
    }

    pub(crate) fn index_of(&self, id: UnitId) -> Option<usize> {
        self.units.binary_search_by_key(&id, |u| u.id).ok()
    }

    pub fn unit(&self, id: UnitId) -> Option<&Unit> {
        self.index_of(id).map(|i| &self.units[i])
    }

    pub(crate) fn unit_mut(&mut self, id: UnitId) -> Option<&mut Unit> {
        let i = self.index_of(id)?;
        Some(&mut self.units[i])
    }

    /// Adds a unit at full HP and mana with the next id. Until the next vision phase
    /// only its own team sees it (both teams, for a structure).
    pub(crate) fn spawn_unit(
        &mut self,
        team: Option<Team>,
        kind: UnitKind,
        pos: Vec2,
        radius: f32,
        base: Stats,
    ) -> UnitId {
        let id = UnitId(self.next_id);
        self.next_id += 1;
        let stats = effective_stats(&self.balance().combat, &base, &StatMods::default(), 0.0);
        let visible_to = vision::initial_visibility(team, &kind);
        for team in Team::ALL {
            if visible_to[team.index()] {
                self.sightings[team.index()].note(id);
            }
        }
        self.units.push(Unit {
            id,
            team,
            kind,
            pos,
            radius,
            hp: stats.max_hp,
            mana: stats.max_mana,
            base,
            stats,
            statuses: Vec::new(),
            attack: AttackState::default(),
            path: Vec::new(),
            path_goal: None,
            repath_at: 0,
            dash: None,
            alive: true,
            visible_to,
        });
        id
    }

    pub fn champion_id(&self, seat: Seat) -> UnitId {
        self.champion_ids[seat.0 as usize]
    }

    pub fn champion(&self, seat: Seat) -> &Unit {
        self.unit(self.champion_id(seat))
            .expect("champions are never removed")
    }

    pub fn champion_state(&self, seat: Seat) -> &ChampionState {
        self.champion(seat)
            .champion()
            .expect("champion units hold champion state")
    }

    /// Advances the match by one tick: casts issued since the last tick resolve,
    /// then the phases run; recalls that survived the tick's damage complete just
    /// before vision. Does nothing once the match has an outcome.
    pub fn tick(&mut self) {
        if self.outcome.is_some() {
            return;
        }
        if let Some(drill) = &mut self.drill {
            drill.events.clear();
        }
        let before = self
            .config
            .player_controls
            .then(|| crate::presentation::before(self));
        champions::resolve_casts(self);
        self.spawn_phase();
        self.status_phase();
        self.ai_phase();
        self.movement_phase();
        let grace_candidates = combat::combat_phase(self);
        self.death_phase(grace_candidates);
        controller::recall_phase(self);
        vision::vision_phase(self);
        if let Some(old) = before {
            crate::presentation::publish(self, &old);
        }
        self.cleanup_phase();
    }

    pub fn advance(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.tick();
        }
    }

    pub fn game_secs(&self) -> f32 {
        self.tick as f32 / TICKS_PER_SEC as f32
    }

    /// Minion waves, passive income, champion respawns, barracks respawns, camps,
    /// epic objectives, and stealth ward charges.
    fn spawn_phase(&mut self) {
        minions::spawn_phase(self);
        economy::spawn_phase(self);
        structures::spawn_phase(self);
        jungle::spawn_phase(self);
        vision::recharge_wards(self);
    }

    /// Expires statuses, applies burns and regeneration, and recomputes effective stats.
    /// Burns land together: those that bring a unit to zero HP between them are all
    /// lethal (`Game::record_kills_together`).
    fn status_phase(&mut self) {
        let now = self.tick;
        let mut spared = Vec::new();
        for i in 0..self.units.len() {
            if !self.units[i].alive {
                continue;
            }
            self.units[i].statuses.retain(|s| s.expires_at > now);
            let u = &self.units[i];
            let (id, hp_regen, mana_regen) = (u.id, u.stats.hp_regen, u.stats.mana_regen);
            let potion_hps = items::heal_rate(u);
            let burns: Vec<(f32, Option<UnitId>)> = u
                .statuses
                .iter()
                .filter_map(|s| match s.kind {
                    StatusKind::Burn { dps } => Some((dps, s.source)),
                    _ => None,
                })
                .collect();
            for (dps, source) in burns {
                self.apply_damage(id, dps * DT, DamageType::True, source);
                if self.units[i].hp > 0.0 {
                    spared.push((id, source));
                }
            }
            self.heal(id, (hp_regen + potion_hps) * DT);
            let balance = &self.config.balance;
            let u = &mut self.units[i];
            let mods = u.mods() + items::persistent_mods(balance, u);
            u.mana = (u.mana + mana_regen * DT).min(u.stats.max_mana);
            u.stats = effective_stats(&balance.combat, &u.base, &mods, u.strongest_slow());
            u.hp = u.hp.min(u.stats.max_hp);
            u.mana = u.mana.min(u.stats.max_mana);
            if u.is_stunned() {
                u.attack.cancel(now);
            }
        }
        structures::fountain_phase(self);
        self.record_kills_together(&spared);
    }

    /// Champions carry out their standing orders, each seeing the others' attack
    /// targets as they were when the phase began (so seat order does not matter);
    /// minions, towers, and monsters pick targets and act.
    fn ai_phase(&mut self) {
        let targets = Seat::ALL.map(|s| self.champion(s).attack.target);
        for seat in Seat::ALL {
            controller::run_champion(self, self.champion_id(seat), &targets);
        }
        minions::minion_phase(self);
        structures::tower_phase(self);
        jungle::monster_phase(self);
    }

    /// Dashes advance, then units that can move follow their paths at their move speed.
    fn movement_phase(&mut self) {
        effects::advance_dashes(self);
        let mut traffic = self
            .config
            .player_controls
            .then(|| crate::walking::Traffic::new(&self.units));
        let mut ranks = minions::formation::snapshot(&self.units);
        for u in &mut self.units {
            if !u.can_act() || u.is_immobile() || u.dash.is_some() {
                continue;
            }
            if let Some(traffic) = &mut traffic
                && u.champion().is_some()
            {
                traffic.walk(u, &self.map.grid);
                continue;
            }
            let mut budget = u.stats.move_speed * DT;
            while let Some(&waypoint) = u.path.first() {
                let d = u.pos.distance(waypoint);
                if d > budget {
                    u.pos = if matches!(u.kind, UnitKind::Minion(_)) {
                        u.pos + minions::formation::step((waypoint - u.pos).clamp_length(budget))
                    } else {
                        u.pos.move_towards(waypoint, budget)
                    };
                    break;
                }
                u.pos = waypoint;
                budget -= d;
                u.path.remove(0);
            }
        }
        minions::formation::separate(self, &mut ranks);
    }

    /// Units at zero HP die, all at once so that rewards do not depend on id order,
    /// and lose their camp buffs and Titan blessing (`jungle::ends_at_death`); then
    /// gold, experience, buffs, and respawn timers are settled and champion,
    /// structure, and epic objective deaths are recorded as events.
    fn death_phase(&mut self, grace_candidates: Vec<UnitId>) {
        let mut deferred = Vec::new();
        let blows = std::mem::take(&mut self.killing_blows);
        let mut dead = Vec::new();
        for u in &mut self.units {
            if !u.alive || (u.hp > 0.0 && !self.minion_death_grace.contains(&u.id)) {
                continue;
            }
            if grace_candidates.contains(&u.id) {
                u.hp = 1.0;
                deferred.push(u.id);
                continue;
            }
            u.alive = false;
            u.hp = 0.0;
            u.path.clear();
            u.path_goal = None;
            u.dash = None;
            u.attack.cancel(self.tick);
            u.statuses.retain(|s| !jungle::ends_at_death(s.kind));
            let sources: Vec<Option<UnitId>> = blows
                .iter()
                .filter(|(victim, _)| *victim == u.id)
                .map(|(_, s)| *s)
                .collect();
            dead.push((u.id, sources));
        }
        // Settling grants experience, so what it reads is captured up front.
        let snapshots: Vec<_> = dead
            .iter()
            .map(|(id, _)| economy::snapshot(self, *id))
            .collect();
        for ((id, sources), snap) in dead.into_iter().zip(snapshots) {
            let u = self.unit(id).expect("dead units stay until cleanup");
            let event = match (&u.kind, u.team) {
                (UnitKind::Champion(c), _) => {
                    let seat = c.seat;
                    let (killer, assists) = economy::champion_died(
                        self,
                        id,
                        &sources,
                        snap.as_ref().expect("champion snapshot"),
                    );
                    Some(Event::ChampionKilled {
                        victim: seat,
                        killer,
                        assists,
                    })
                }
                (UnitKind::Structure(s), Some(team)) => {
                    let kind = s.kind;
                    let by = economy::credit_kill(self, id, &sources)
                        .and_then(|s| self.unit(s))
                        .filter(|k| k.team != Some(team))
                        .and_then(Unit::seat);
                    structures::structure_died(self, id, team, kind);
                    Some(Event::StructureDestroyed { team, kind, by })
                }
                (UnitKind::Minion(_), _) => {
                    let credited = economy::credit_kill(self, id, &sources);
                    economy::minion_died(self, id, credited);
                    None
                }
                (UnitKind::Monster(_), _) => {
                    let credited = economy::credit_kill(self, id, &sources);
                    jungle::monster_died(self, id, credited)
                }
                _ => None,
            };
            if let Some(e) = event {
                self.events.push((self.tick, e));
            }
        }
        self.minion_death_grace = deferred;
        structures::check_outcome(self);
    }

    fn cleanup_phase(&mut self) {
        minions::cleanup_phase(self);
        jungle::cleanup_phase(self);
        vision::cleanup_phase(self);
        effects::cleanup_phase(self);
        self.tick += 1;
    }

    pub(crate) fn record_killing_blow(&mut self, victim: UnitId, source: Option<UnitId>) {
        self.killing_blows.push((victim, source));
    }

    /// Records as lethal each of `spared`, the hits (target, source) of one phase that
    /// left their target HP, whose target the phase's later hits brought to zero HP:
    /// the hits of a phase land together, so they killed it together, whatever their
    /// order. (Hits landing at zero HP are recorded by `apply_damage`.)
    pub(crate) fn record_kills_together(&mut self, spared: &[(UnitId, Option<UnitId>)]) {
        for &(target, source) in spared {
            if self.unit(target).is_some_and(|t| t.alive && t.hp <= 0.0) {
                self.record_killing_blow(target, source);
            }
        }
    }
}

/// Where a champion appears in its fountain.
pub(crate) fn spawn_point(map: &MapData, seat: Seat) -> Vec2 {
    let (dx, dy) = SPAWN_OFFSETS[seat.role().index()];
    map.fountains[seat.team().index()] + Vec2::new(dx, dy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orders::{Command, StandingOrder};
    use crate::stats::DamageType;
    use crate::testkit::*;
    use crate::types::secs;
    use crate::unit::{Status, StatusKind};

    /// Guard every non-wave stat, including champion projectiles and spells.
    #[test]
    fn player_pacing_changes_only_wave_attacks() {
        let config = GameConfig::player_match();
        assert!(config.player_controls);
        let mut expected = Balance::default();
        for (minion, speed) in expected.minions.stats.iter_mut().zip([0.9, 0.5, 0.5, 0.67]) {
            minion.attack_speed = speed;
        }
        expected.combat.minion_projectile_speed = 1250.;
        assert_eq!(*config.balance, expected);
    }

    #[test]
    fn new_game_spawns_champions_and_structures() {
        let g = Game::new(GameConfig::default());
        for s in Seat::ALL {
            let c = g.champion(s);
            assert!(c.pos.distance(g.map.fountains[s.team().index()]) < 600.0);
        }
        assert_eq!(
            g.units
                .iter()
                .filter(|u| matches!(u.kind, UnitKind::Structure(_)))
                .count(),
            30
        );
    }

    #[test]
    fn ids_are_structures_then_champions_in_seat_order() {
        let g = Game::new(GameConfig::default());
        for (i, spec) in g.map.structures.iter().enumerate() {
            let u = g.unit(UnitId(i as u32)).unwrap();
            assert_eq!(u.team, Some(spec.team));
            assert_eq!(u.pos, spec.pos);
            assert!(matches!(&u.kind, UnitKind::Structure(s) if s.kind == spec.kind));
            assert!(u.alive && u.hp > 0.0);
            assert_eq!(u.stats.move_speed, 0.0);
        }
        for s in Seat::ALL {
            assert_eq!(g.champion_id(s), UnitId(30 + s.0 as u32));
            let c = g.champion(s);
            assert_eq!(c.seat(), Some(s));
            assert_eq!(c.team, Some(s.team()));
            assert_eq!(c.hp, c.stats.max_hp);
            assert!(g.map.grid.is_walkable(c.pos));
        }
        assert!(g.units.windows(2).all(|w| w[0].id < w[1].id));
    }

    #[test]
    fn champion_death_emits_event_and_marks_dead() {
        let mut g = sandbox();
        let (killer, victim) = (g.champion_id(Seat(0)), g.champion_id(Seat(5)));
        g.apply_damage(victim, 10_000.0, DamageType::True, Some(killer));
        g.tick();
        assert!(!g.champion(Seat(5)).alive);
        assert!(g.events.iter().any(|(_, e)| matches!(
            e,
            Event::ChampionKilled {
                victim: Seat(5),
                killer: Some(Seat(0)),
                ..
            }
        )));
    }

    #[test]
    fn statuses_expire_and_burns_deal_true_damage() {
        let mut g = sandbox();
        let d = spawn_dummy(&mut g, None, open_point(0), 1000.0);
        g.unit_mut(d).unwrap().statuses.push(Status {
            kind: StatusKind::Burn { dps: 100.0 },
            expires_at: secs(1.0),
            source: None,
        });
        run_secs(&mut g, 2.0);
        assert_eq!(g.game_secs(), 2.0);
        let u = g.unit(d).unwrap();
        assert_eq!(u.hp, 900.0);
        assert!(u.statuses.is_empty());
    }

    /// A unit's burns land together in the status phase, so when they bring it to zero
    /// HP between them each is lethal, though none is alone: a neutral monster that one
    /// tick each of Blue's and Red's burns kills goes to either side at random, though
    /// Blue's burn was given first.
    #[test]
    fn burns_that_kill_together_are_all_lethal() {
        let trials = 40;
        let mut blue = 0;
        for seed in 0..trials {
            let mut g = Game::new(GameConfig::sandbox(seed));
            let dps = 100.0;
            let m = spawn_monster(&mut g, open_point(0), 1.5 * dps * DT);
            for seat in [Seat(0), Seat(5)] {
                let source = Some(g.champion_id(seat));
                g.unit_mut(m).unwrap().statuses.push(Status {
                    kind: StatusKind::Burn { dps },
                    expires_at: secs(1.0),
                    source,
                });
            }
            g.tick();
            let kills = |s| g.champion_state(Seat(s)).log.monster_kills;
            assert_eq!(kills(0) + kills(5), 1, "seed {seed}");
            blue += u32::from(kills(0) == 1);
        }
        assert!((8..=32).contains(&blue), "Blue credited {blue} of {trials}");
    }

    #[test]
    fn regeneration_is_capped_at_max() {
        let mut g = sandbox();
        place(&mut g, Seat(0), open_point(0)); // outside the fountain
        let id = g.champion_id(Seat(0));
        let (max_hp, regen) = (
            g.champion(Seat(0)).stats.max_hp,
            g.champion(Seat(0)).stats.hp_regen,
        );
        g.unit_mut(id).unwrap().hp = max_hp - 100.0;
        run_secs(&mut g, 1.0);
        assert!((g.champion(Seat(0)).hp - (max_hp - 100.0 + regen)).abs() < 0.01);
        run_secs(&mut g, 100.0);
        assert_eq!(g.champion(Seat(0)).hp, max_hp);
    }

    #[test]
    fn identical_games_hash_identically() {
        let (mut a, mut b) = (sandbox(), sandbox());
        for g in [&mut a, &mut b] {
            g.issue(
                Seat(0),
                Command::Order(StandingOrder::MoveTo(Vec2::new(4000.0, 4000.0))),
            )
            .unwrap();
            g.advance(200);
        }
        assert_eq!(a.state_hash(), b.state_hash());
        a.advance(1);
        assert_ne!(a.state_hash(), b.state_hash());
    }
}
