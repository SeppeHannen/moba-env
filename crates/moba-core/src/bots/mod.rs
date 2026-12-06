//! Scripted bots (spec section 9): a rule-based player for every seat.
//!
//! A bot knows what an agent in its seat knows: its `SeatObservation`, the map, and
//! the rules (`Balance`: item prices, ability ranges and costs). It acts only through
//! commands, which `run_bot_match` hands to `Game::issue_observed`, and mostly by
//! picking standing orders that the controller carries out tick by tick.
//!
//! Each decision a bot spends its skill points by its champion's default order and
//! shops (in the fountain or while dead), then picks one standing order and a few
//! immediate actions, in priority: stay alive, fight, join an epic objective the team
//! was called to, go home to shop, and last its role's routine (`laner`, `jungler`,
//! `support`). It re-issues no order it already has and checks gold, cooldowns,
//! mana, and range first, so few of its commands are rejected. Its own `Rng` jitters
//! a few thresholds and timings, so the mirrored teams do not play mirrored games.
//!
//! The numbers below tune the bots, not the game; they are not part of `Balance`.

mod jungler;
mod laner;
mod support;

use crate::balance::Balance;
use crate::champions::{ChampionKind, default_level_order};
use crate::game::{Game, GameConfig};
use crate::items::{ItemId, ItemSlot, SLOTS};
use crate::map::{BushId, MapData, Objective, StructureKind};
use crate::math::Vec2;
use crate::observe::{AllyView, EnemyChampionView, SeatObservation, UnitViewKind};
use crate::orders::{Action, Command, PingKind, Reject, StandingOrder, WardKind};
use crate::rng::{Rng, derive_seed};
use crate::ties;
use crate::types::{Role, Seat, Slot, TICKS_PER_SEC, Team, Tick, UnitId};
use crate::unit::StatusKind;
use std::sync::Arc;

/// Below a fraction of max HP drawn from this range a bot goes home; each bot draws
/// its own, again after every completed recall. Leaving early keeps fights from
/// turning into quick finishes of champions that stayed too long.
const HOME_HP: (f32, f32) = (0.4, 0.55);
/// A bot recalls to shop once it can pay for its next item and holds at least this
/// much gold, plus up to `RICH_JITTER` drawn after every completed recall.
const RICH_GOLD: f32 = 700.0;
const RICH_JITTER: f32 = 250.0;
/// Goes home to refill below this fraction of max mana.
const LOW_MANA: f32 = 0.15;
/// Back in the fountain, waits until HP and mana are back to this fraction.
const HEALED: f32 = 0.9;
/// Health Potions bought while the build is young, and the HP fraction to drink at.
const POTIONS: u8 = 2;
const POTION_HP: f32 = 0.6;
/// Casts Heal below this HP fraction when an enemy champion is near.
const HEAL_HP: f32 = 0.25;
/// Recalls only with no visible enemy champion this close, nor enemy minion within
/// `MINION_SAFE_RADIUS` (centre to centre); a recall under way is dropped for a walk
/// home once an enemy champion comes within `RECALL_ABORT_RADIUS`.
const SAFE_RADIUS: f32 = 1300.0;
const MINION_SAFE_RADIUS: f32 = 700.0;
const RECALL_ABORT_RADIUS: f32 = 900.0;
/// Falling back, a bot heads for a standing allied tower at least this much closer to
/// its fountain than it is, and stands this far behind it.
const RETREAT_STEP: f32 = 300.0;
const BEHIND_TOWER: f32 = 300.0;
/// Starts fights with visible enemy champions this close, at or above `FIGHT_HP`.
const ENGAGE_RADIUS: f32 = 750.0;
const FIGHT_HP: f32 = 0.45;
/// Starts a fight when its side's strength around the target is at least
/// `ENGAGE_ODDS` times the enemies', fights back when hit down to `KEEP_ODDS`, and
/// falls back below `KEEP_ODDS` when hit or below `FLEE_ODDS` otherwise.
const ENGAGE_ODDS: f32 = 1.2;
const KEEP_ODDS: f32 = 0.8;
const FLEE_ODDS: f32 = 0.5;
/// Champions this close to a fight's target count toward its strength.
const FIGHT_RADIUS: f32 = 1200.0;
/// Strength per level, as a fraction of HP.
const LEVEL_WEIGHT: f32 = 0.1;
/// An allied tower near the target multiplies its side's strength by this.
const TOWER_ODDS: f32 = 1.5;
/// A target this close to a standing enemy tower is left alone unless below
/// `DIVE_HP` while the bot is above `FIGHT_HP`.
const TOWER_DANGER: f32 = 950.0;
const DIVE_HP: f32 = 0.2;
/// Drops a fight whose target gets this far away.
const CHASE_RADIUS: f32 = 1400.0;
/// Losing this fraction of max HP between decisions with an enemy champion close
/// means being attacked.
const HIT_FRAC: f32 = 0.02;
/// After a cast that moves the champion, other casts and recall wait this long for
/// the dash to end.
const SETTLE_TICKS: Tick = 10;
/// Range checks keep this margin, so positions measured between ticks still pass.
const RANGE_MARGIN: f32 = 15.0;
/// An objective ping within this distance of a pit calls the team there for
/// `CALL_SECS`, and for as long as a bot fights the objective after that. Bots at or
/// above `JOIN_HP` (every role for Titan, all but top for Ember) gather at the pit,
/// and start the objective once `CALLED` allies (Ember, then Titan) stand within
/// `GATHER_RADIUS` of it; when too few allies can come, nobody waits there.
const CALL_PIT_RADIUS: f32 = 1000.0;
const CALL_SECS: f32 = 45.0;
const CALLED: [usize; 2] = [3, 4];
const GATHER_RADIUS: f32 = 1000.0;
const JOIN_HP: f32 = 0.65;

/// What one seat's bot remembers between decisions.
pub struct ScriptedBot {
    seat: Seat,
    rng: Rng,
    balance: Arc<Balance>,
    /// Goes home below this fraction of max HP.
    home_hp: f32,
    /// Gold beyond `RICH_GOLD` it wants before recalling to shop.
    rich_extra: f32,
    /// HP at the previous decision, to notice being hit.
    last_hp: f32,
    /// Casts and recall wait until this tick (see `SETTLE_TICKS`).
    settled_at: Tick,
    /// Whether a recall was under way, or issued, at the previous decision.
    recalling: bool,
    /// The epic objective the team was called to, and the game second the call lapses
    /// unless the bot is fighting it.
    call: Option<(Objective, f32)>,
    /// The bushes this bot wards, each with a walkable point inside it; found from the
    /// map on the first decision.
    ward_spots: Option<Vec<(BushId, Vec2)>>,
    jungle: jungler::Memory,
}

impl ScriptedBot {
    /// A bot for `seat` that knows the default rules.
    pub fn new(seat: Seat, seed: u64) -> ScriptedBot {
        ScriptedBot::with_balance(seat, seed, Arc::new(Balance::default()))
    }

    /// A bot for `seat` in a match played with `balance`. `seed` is the game's seed;
    /// the bot draws from its own key, derived from it for the seat.
    pub fn with_balance(seat: Seat, seed: u64, balance: Arc<Balance>) -> ScriptedBot {
        let rng = Rng::new(derive_seed(seed, &format!("moba/bot/{}", seat.0)));
        let mut bot = ScriptedBot {
            seat,
            rng,
            balance,
            home_hp: 0.0,
            rich_extra: 0.0,
            last_hp: 0.0,
            settled_at: 0,
            recalling: false,
            call: None,
            ward_spots: None,
            jungle: jungler::Memory::default(),
        };
        bot.draw_thresholds();
        bot
    }

    /// The commands for this decision, from what the seat observes now.
    pub fn decide(&mut self, obs: &SeatObservation, map: &MapData) -> Vec<Command> {
        let balance = Arc::clone(&self.balance);
        let cx = Ctx {
            obs,
            map,
            b: &balance,
            team: self.seat.team(),
            now: obs.game_secs,
        };
        if self.ward_spots.is_none() {
            self.ward_spots = Some(ward_spots(map, self.seat));
        }
        self.hear_calls(&cx);
        // A recall that was under way and is over with the champion in its fountain
        // completed (one cut short leaves it where it was).
        let recalling = obs.me.recall_secs_left.is_some();
        if self.recalling && !recalling && cx.in_fountain() {
            self.draw_thresholds();
        }
        self.recalling = recalling;
        let mut cmds = level_up(&cx);
        let gold = shop(&cx, &mut cmds);
        if obs.me.respawn_secs.is_some() {
            self.jungle.prev_order = None;
            return cmds;
        }
        if self.seat.role() == Role::Jungle {
            jungler::remember(self, &cx);
        }
        let mut plan = Plan::default();
        self.play(&cx, gold, &mut plan);
        // What the champion's order is once these commands are in: a recall holds.
        let order = match (plan.acts.contains(&Action::Recall), plan.order) {
            (true, _) => StandingOrder::Hold,
            (false, Some(order)) => order,
            (false, None) => obs.me.order.clone(),
        };
        if order != obs.me.order && !plan.acts.contains(&Action::Recall) {
            cmds.push(Command::Order(order.clone()));
        }
        cmds.extend(plan.acts.into_iter().map(Command::Act));
        self.last_hp = obs.me.hp;
        self.jungle.prev_order = Some(order);
        cmds
    }

    fn draw_thresholds(&mut self) {
        let (lo, hi) = HOME_HP;
        self.home_hp = lo + (hi - lo) * self.rng.next_f32();
        self.rich_extra = RICH_JITTER * self.rng.next_f32();
    }

    /// HP lost since the previous decision, net of healing.
    fn hp_lost(&self, cx: &Ctx) -> f32 {
        self.last_hp - cx.obs.me.hp
    }

    fn settled(&self, cx: &Ctx) -> bool {
        cx.obs.tick >= self.settled_at
    }

    /// Notes a cast that moves the champion.
    fn moved(&mut self, cx: &Ctx) {
        self.settled_at = cx.obs.tick + SETTLE_TICKS;
    }

    /// Picks the standing order and immediate actions of a living champion.
    fn play(&mut self, cx: &Ctx, gold: f32, plan: &mut Plan) {
        let me = &cx.obs.me;
        drink(cx, plan);
        if me.recall_secs_left.is_some() {
            if cx.enemy_within(me.pos, RECALL_ABORT_RADIUS) {
                plan.order = Some(StandingOrder::MoveTo(cx.retreat_point()));
            }
            return;
        }
        if cx.in_fountain() {
            if cx.hp_frac() < HEALED || cx.mana_frac() < HEALED {
                plan.order = Some(StandingOrder::Hold);
                return;
            }
        } else {
            self.cast_heal(cx, plan);
            if self.seat.role() == Role::Support {
                support::spells(self, cx, plan);
            }
        }
        if cx.hp_frac() < self.home_hp {
            self.go_home(cx, plan);
            return;
        }
        match self.stance(cx) {
            Stance::Fight(target) => {
                let cast = fight_casts(me.champion);
                plan.order = Some(StandingOrder::AttackUnit { target, cast });
                return;
            }
            Stance::Flee => {
                plan.order = Some(StandingOrder::MoveTo(cx.retreat_point()));
                return;
            }
            Stance::Calm => {}
        }
        if let Some(order) = self.objective_order(cx) {
            plan.order = Some(order);
            return;
        }
        if self.wants_home(cx, gold) {
            self.go_home(cx, plan);
            return;
        }
        match self.seat.role() {
            Role::Top | Role::Mid | Role::Bot => laner::routine(self, cx, plan),
            Role::Jungle => jungler::routine(self, cx, plan),
            Role::Support => support::routine(self, cx, plan),
        }
    }

    /// Recalls when it is safe and nothing planned would cancel the channel; otherwise
    /// falls back toward the fountain.
    fn go_home(&mut self, cx: &Ctx, plan: &mut Plan) {
        if cx.in_fountain() {
            plan.order = Some(StandingOrder::Hold);
            return;
        }
        let casting = plan.acts.iter().any(|a| {
            matches!(
                a,
                Action::Cast { .. } | Action::Heal | Action::Flash(_) | Action::Smite(_)
            )
        });
        // Damage would end the channel: something unseen, a tower, or a monster is
        // hitting the champion.
        let hit = self.hp_lost(cx) > 0.0;
        if cx.safe() && !hit && !cx.stunned() && self.settled(cx) && !casting {
            plan.acts.push(Action::Recall);
            self.recalling = true;
        } else {
            plan.order = Some(StandingOrder::MoveTo(cx.retreat_point()));
        }
    }

    /// Rich enough for the next item, or short of mana.
    fn wants_home(&self, cx: &Ctx, gold: f32) -> bool {
        if cx.in_fountain() {
            return false;
        }
        let me = &cx.obs.me;
        let rich = next_item(me.champion, &me.items)
            .is_some_and(|id| gold >= cx.b.item(id).cost.max(RICH_GOLD + self.rich_extra));
        rich || cx.mana_frac() < LOW_MANA
    }

    /// Heal when low with an enemy champion close; the jungler has Smite instead.
    fn cast_heal(&self, cx: &Ctx, plan: &mut Plan) {
        let me = &cx.obs.me;
        if self.seat.role() != Role::Jungle
            && cx.hp_frac() < HEAL_HP
            && me.spell_cd_secs <= 0.0
            && !cx.stunned()
            && self.settled(cx)
            && cx.enemy_within(me.pos, ENGAGE_RADIUS)
        {
            plan.acts.push(Action::Heal);
        }
    }

    /// Whether to fight an enemy champion, fall back, or carry on.
    fn stance(&self, cx: &Ctx) -> Stance {
        let me = &cx.obs.me;
        if let StandingOrder::AttackUnit { target, .. } = me.order
            && let Some(e) = cx.enemy(target)
            && me.pos.distance(e.pos) <= CHASE_RADIUS
            && cx.odds(e.pos) >= KEEP_ODDS
            && !cx.dive(e)
        {
            return Stance::Fight(target);
        }
        let close = |e: &&EnemyChampionView| e.pos.distance(me.pos) <= ENGAGE_RADIUS;
        let hit = self.hp_lost(cx) > HIT_FRAC * me.stats.max_hp;
        let under_attack = hit && cx.enemies().any(|e| close(&e));
        let starts = cx.hp_frac() >= FIGHT_HP && self.starts_fights(cx);
        let reach = match self.seat.role() {
            Role::Jungle => jungler::GANK_RADIUS,
            _ => ENGAGE_RADIUS,
        };
        let target = cx
            .enemies()
            .filter(|e| e.pos.distance(me.pos) <= reach && !cx.dive(e))
            .filter(|e| {
                let odds = cx.odds(e.pos);
                let near = close(e);
                (starts && odds >= ENGAGE_ODDS && (near || jungler::gankable(cx, e)))
                    || (under_attack && near && odds >= KEEP_ODDS)
            })
            .min_by(|a, b| a.hp.total_cmp(&b.hp).then(a.seat.cmp(&b.seat)));
        if let Some(e) = target {
            return Stance::Fight(e.id);
        }
        let floor = if under_attack { KEEP_ODDS } else { FLEE_ODDS };
        if cx.enemies().filter(close).any(|e| cx.odds(e.pos) < floor) {
            Stance::Flee
        } else {
            Stance::Calm
        }
    }

    /// A support beside its bot laner leaves the choice of fights to it (`Follow`).
    fn starts_fights(&self, cx: &Ctx) -> bool {
        self.seat.role() != Role::Support || support::carry_near(cx).is_none()
    }

    /// Follows the team's latest objective ping until the objective dies, or until the
    /// call lapses while the bot is not fighting it.
    fn hear_calls(&mut self, cx: &Ctx) {
        for p in cx
            .obs
            .pings
            .iter()
            .filter(|p| p.kind == PingKind::Objective)
        {
            let called = [Objective::Ember, Objective::Titan]
                .into_iter()
                .find(|&o| cx.map.pit(o).distance(p.pos) <= CALL_PIT_RADIUS);
            if let Some(o) = called {
                self.call = Some((o, p.tick as f32 / TICKS_PER_SEC as f32 + CALL_SECS));
            }
        }
        if let Some((o, until)) = self.call {
            let fighting = cx.obs.me.order == StandingOrder::TakeObjective(o);
            if !cx.objective_alive(o) || (cx.now > until && !fighting) {
                self.call = None;
            }
        }
    }

    /// The order a called objective needs from this bot: gather at the pit (waiting
    /// there), then fight the monster once enough allies are there, and keep at it
    /// until going home. Skips a gather too few allies can join: an ally counts when
    /// it stands at the pit, or when it is healthy enough to join and could walk to
    /// the pit at its champion's base move speed before the call lapses. Allies'
    /// orders and recalls are private, so this reads only where they stand and their HP.
    fn objective_order(&self, cx: &Ctx) -> Option<StandingOrder> {
        let (o, until) = self.call?;
        let me = &cx.obs.me;
        let take = StandingOrder::TakeObjective(o);
        if me.order == take {
            return Some(take);
        }
        let pit = cx.map.pit(o);
        let near = |p: Vec2| p.distance(pit) <= GATHER_RADIUS;
        let joins = |seat: Seat, hp_frac: f32| {
            (o == Objective::Titan || seat.role() != Role::Top) && hp_frac >= JOIN_HP
        };
        if !joins(self.seat, cx.hp_frac()) {
            return None;
        }
        let allies: Vec<&AllyView> = cx.living_allies().collect();
        let in_time = |a: &AllyView| {
            let speed = cx.b.champion(a.champion).base.move_speed.max(1.0);
            cx.now + a.pos.distance(pit) / speed <= until
        };
        let can_come = allies
            .iter()
            .filter(|a| near(a.pos) || (joins(a.seat, a.hp / a.max_hp.max(1.0)) && in_time(a)))
            .count();
        let needed = CALLED[o as usize];
        if 1 + can_come < needed {
            return None;
        }
        let here = near(me.pos);
        let gathered = allies.iter().filter(|a| near(a.pos)).count() + usize::from(here);
        Some(if gathered >= needed {
            take
        } else if here {
            StandingOrder::Hold
        } else {
            StandingOrder::MoveTo(pit)
        })
    }

    /// A stealth ward for the nearest unwarded bush of this bot's within reach.
    fn ward_in_reach(&self, cx: &Ctx) -> Option<Action> {
        let me = &cx.obs.me;
        if me.ward_charges == 0 {
            return None;
        }
        let reach = cx.b.vision.ward_place_range - RANGE_MARGIN;
        let spots = self.ward_spots.as_deref().unwrap_or_default();
        let in_reach = spots
            .iter()
            .filter(|&&(bush, p)| p.distance(me.pos) <= reach && !cx.warded(bush));
        let &(_, pos) = nearest_spot(cx.team, me.pos, in_reach)?;
        Some(Action::PlaceWard {
            pos,
            kind: WardKind::Stealth,
        })
    }
}

/// A decision's standing order (`None` keeps the current one) and immediate actions.
#[derive(Default)]
struct Plan {
    order: Option<StandingOrder>,
    acts: Vec<Action>,
}

enum Stance {
    Fight(UnitId),
    Flee,
    Calm,
}

/// What one decision reads: the observation, the map, and the rules.
struct Ctx<'a> {
    obs: &'a SeatObservation,
    map: &'a MapData,
    b: &'a Balance,
    team: Team,
    /// Game seconds.
    now: f32,
}

impl Ctx<'_> {
    fn hp_frac(&self) -> f32 {
        let me = &self.obs.me;
        me.hp / me.stats.max_hp.max(1.0)
    }

    fn mana_frac(&self) -> f32 {
        let me = &self.obs.me;
        if me.stats.max_mana > 0.0 {
            me.mana / me.stats.max_mana
        } else {
            1.0
        }
    }

    fn fountain(&self) -> Vec2 {
        self.map.fountains[self.team.index()]
    }

    fn in_fountain_at(&self, p: Vec2) -> bool {
        p.distance(self.fountain()) <= self.map.fountain_radius
    }

    fn in_fountain(&self) -> bool {
        self.in_fountain_at(self.obs.me.pos)
    }

    fn has_status(&self, f: impl Fn(&StatusKind) -> bool) -> bool {
        self.obs.me.statuses.iter().any(|s| f(&s.kind))
    }

    fn stunned(&self) -> bool {
        self.has_status(|k| *k == StatusKind::Stun)
    }

    fn rooted(&self) -> bool {
        self.has_status(|k| *k == StatusKind::Root)
    }

    /// The mana `slot` costs, when it is learned and ready and the champion can cast.
    fn cost(&self, slot: Slot) -> Option<f32> {
        let me = &self.obs.me;
        let rank = me.ranks[slot.index()];
        let def = &self.b.champion(me.champion).abilities[slot.index()];
        let ready = rank > 0 && me.cooldowns_secs[slot.index()] <= 0.0 && !self.stunned();
        ready.then(|| def.mana[usize::from(rank - 1)])
    }

    /// The range of `slot`.
    fn range(&self, slot: Slot) -> f32 {
        self.b.champion(self.obs.me.champion).abilities[slot.index()].range
    }

    /// Whether a unit of `radius` at `p` is within `range` of the champion, edge to edge.
    fn reaches(&self, p: Vec2, radius: f32, range: f32) -> bool {
        let me = self.b.combat.champion_radius;
        self.obs.me.pos.distance(p) <= range + me + radius - RANGE_MARGIN
    }

    fn living_allies(&self) -> impl Iterator<Item = &AllyView> {
        self.obs
            .allies
            .iter()
            .filter(|a| a.respawn_secs.is_none() && a.hp > 0.0)
    }

    fn enemies(&self) -> impl Iterator<Item = &EnemyChampionView> {
        self.obs.enemies.iter().filter(|e| e.hp > 0.0)
    }

    fn enemy(&self, id: UnitId) -> Option<&EnemyChampionView> {
        self.enemies().find(|e| e.id == id)
    }

    fn enemy_within(&self, p: Vec2, r: f32) -> bool {
        self.enemies().any(|e| e.pos.distance(p) <= r)
    }

    /// Whether the team plays together in mid lane, the shortest way to the enemy core:
    /// while it holds the Titan blessing, laners and the jungler push mid and the support
    /// follows its bot laner there. Alone in their lanes, or grouped without the
    /// blessing, evenly matched teams never break a base.
    fn grouped(&self) -> bool {
        self.obs.score.titan_blessing_secs.is_some()
    }

    fn objective_alive(&self, o: Objective) -> bool {
        self.obs
            .objectives
            .iter()
            .any(|v| v.objective == o && v.alive)
    }

    /// Whether a standing tower of `team` is within `TOWER_DANGER` of `p`.
    fn tower_near(&self, team: Team, p: Vec2) -> bool {
        self.obs.structures.iter().any(|s| {
            s.team == team && s.alive && shoots(s.kind) && s.pos.distance(p) <= TOWER_DANGER
        })
    }

    /// Our strength against the enemies' around `at`: this champion and the living
    /// allies and visible enemy champions within `FIGHT_RADIUS` of it, each counted by
    /// HP and level, with an allied tower there on our side.
    fn odds(&self, at: Vec2) -> f32 {
        let me = &self.obs.me;
        let strength = |hp: f32, level: u8| hp * (1.0 + LEVEL_WEIGHT * f32::from(level));
        let ours: f32 = strength(me.hp, me.level)
            + self
                .living_allies()
                .filter(|a| a.pos.distance(at) <= FIGHT_RADIUS)
                .map(|a| strength(a.hp, a.level))
                .sum::<f32>();
        let theirs: f32 = self
            .enemies()
            .filter(|e| e.pos.distance(at) <= FIGHT_RADIUS)
            .map(|e| strength(e.hp, e.level))
            .sum();
        let tower = if self.tower_near(self.team, at) {
            TOWER_ODDS
        } else {
            1.0
        };
        if theirs > 0.0 {
            ours * tower / theirs
        } else {
            f32::INFINITY
        }
    }

    /// Fighting `e` means going under an enemy tower: allowed only to finish it off.
    fn dive(&self, e: &EnemyChampionView) -> bool {
        let finish = e.hp < DIVE_HP * e.max_hp && self.hp_frac() >= FIGHT_HP;
        self.tower_near(self.team.other(), e.pos) && !finish
    }

    /// Safe to channel a recall: no visible enemy champion or minion close.
    fn safe(&self) -> bool {
        let me = self.obs.me.pos;
        let minion_close = self.obs.units.iter().any(|u| {
            u.team == Some(self.team.other())
                && matches!(u.kind, UnitViewKind::Minion(..))
                && u.pos.distance(me) <= MINION_SAFE_RADIUS
        });
        !self.enemy_within(me, SAFE_RADIUS) && !minion_close
    }

    /// Where to fall back to: behind the nearest standing allied tower that is closer
    /// to the fountain than the champion is, else the fountain. (`Retreat` would walk
    /// on past that tower to the fountain.)
    fn retreat_point(&self) -> Vec2 {
        let (me, fountain) = (self.obs.me.pos, self.fountain());
        let home = me.distance(fountain);
        self.obs
            .structures
            .iter()
            .filter(|s| s.team == self.team && s.alive && shoots(s.kind))
            .filter(|s| s.pos.distance(fountain) < home - RETREAT_STEP)
            .min_by(|a, b| a.pos.distance(me).total_cmp(&b.pos.distance(me)))
            .map_or(fountain, |s| s.pos.move_towards(fountain, BEHIND_TOWER))
    }

    /// Whether one of the team's wards stands in `bush`.
    fn warded(&self, bush: BushId) -> bool {
        self.obs.units.iter().any(|u| {
            u.team == Some(self.team)
                && matches!(u.kind, UnitViewKind::Ward(_))
                && self.map.grid.bush_at(u.pos) == Some(bush)
        })
    }
}

fn shoots(kind: StructureKind) -> bool {
    matches!(
        kind,
        StructureKind::Tower { .. } | StructureKind::CoreTower { .. }
    )
}

/// Whether seat `seat` decides on tick `tick` when seats decide every `every` ticks:
/// roles are spread over the period, and both teams' seats of a role decide together.
fn due(seat: Seat, tick: Tick, every: u32) -> bool {
    let every = every.max(1);
    let offset = seat.role().index() as u32 * every / Role::ALL.len() as u32;
    tick % every == offset
}

/// Each champion's items, in the order bought; together they fill the inventory. One
/// cheap starter, then the first big item, so it lands in the spec's 9 to 13 minutes.
fn build(kind: ChampionKind) -> &'static [ItemId] {
    use ItemId::*;
    match kind {
        ChampionKind::Gravel => &[
            VitalityGem,
            Warcleaver,
            Boots,
            PaddedVest,
            BastionPlate,
            NullMantle,
        ],
        ChampionKind::Thorn => &[
            VitalityGem,
            Warcleaver,
            Boots,
            PaddedVest,
            BastionPlate,
            Stormbow,
        ],
        ChampionKind::Vesper => &[
            VitalityGem,
            ArchmageStaff,
            Boots,
            WovenCloak,
            NullMantle,
            FocusOrb,
        ],
        ChampionKind::Quill => &[
            VitalityGem,
            Stormbow,
            Boots,
            PaddedVest,
            NullMantle,
            Warcleaver,
        ],
        ChampionKind::Mender => &[
            VitalityGem,
            SpiritCharm,
            Boots,
            WovenCloak,
            BastionPlate,
            FocusOrb,
        ],
    }
}

/// The abilities a champion casts on the enemy champion it fights (`AttackUnit`):
/// everything aimed at enemies or at itself, but no escape and nothing for allies.
fn fight_casts(kind: ChampionKind) -> Vec<Slot> {
    match kind {
        ChampionKind::Gravel | ChampionKind::Thorn => vec![Slot::Q, Slot::W, Slot::E, Slot::R],
        ChampionKind::Vesper | ChampionKind::Quill => vec![Slot::Q, Slot::W, Slot::R],
        ChampionKind::Mender => vec![Slot::Q],
    }
}

fn holds(items: &[Option<ItemSlot>; SLOTS], id: ItemId) -> u8 {
    items
        .iter()
        .flatten()
        .filter(|s| s.id == id)
        .map(|s| s.count)
        .sum()
}

/// The first item of the champion's build it does not hold.
fn next_item(kind: ChampionKind, items: &[Option<ItemSlot>; SLOTS]) -> Option<ItemId> {
    build(kind)
        .iter()
        .copied()
        .find(|&id| holds(items, id) == 0)
}

/// Spends every skill point, each on the first ability of the default order whose
/// point is still unspent (or, off that order, on any ability that can rank up).
fn level_up(cx: &Ctx) -> Vec<Command> {
    let me = &cx.obs.me;
    let order = default_level_order(me.champion);
    let mut ranks = me.ranks;
    let mut cmds = Vec::new();
    for _ in 0..me.skill_points {
        let can =
            |ranks: &[u8; 4], s: Slot| ranks[s.index()] < crate::abilities::max_rank(s, me.level);
        let mut seen = [0u8; 4];
        let next = order.iter().copied().find(|&s| {
            seen[s.index()] += 1;
            ranks[s.index()] < seen[s.index()] && can(&ranks, s)
        });
        let any = [Slot::Q, Slot::W, Slot::E, Slot::R];
        let Some(slot) = next.or_else(|| any.into_iter().find(|&s| can(&ranks, s))) else {
            break;
        };
        ranks[slot.index()] += 1;
        cmds.push(Command::Act(Action::LevelUp(slot)));
    }
    cmds
}

/// In the fountain or while dead: buys the build's next items in order while gold
/// lasts (selling Health Potions for room when the inventory is full), then, while
/// the build is young, tops potions up to `POTIONS`. Returns the gold left.
fn shop(cx: &Ctx, cmds: &mut Vec<Command>) -> f32 {
    let me = &cx.obs.me;
    let mut gold = me.gold;
    if me.respawn_secs.is_none() && !cx.in_fountain() {
        return gold;
    }
    let mut items = me.items;
    let potion = ItemId::HealthPotion;
    for &id in build(me.champion) {
        if holds(&items, id) > 0 {
            continue;
        }
        let cost = cx.b.item(id).cost;
        if gold < cost {
            break;
        }
        if !items.iter().any(Option::is_none) {
            let Some(slot) = items.iter().position(|s| s.is_some_and(|s| s.id == potion)) else {
                break;
            };
            let count = items[slot].map_or(0, |s| s.count);
            for _ in 0..count {
                cmds.push(Command::Act(Action::Sell(potion)));
            }
            gold += f32::from(count) * cx.b.item(potion).cost * cx.b.shop.sell_refund_frac;
            items[slot] = None;
        }
        let slot = items
            .iter()
            .position(Option::is_none)
            .expect("a slot was freed");
        items[slot] = Some(ItemSlot { id, count: 1 });
        gold -= cost;
        cmds.push(Command::Act(Action::Buy(id)));
    }
    let young = build(me.champion)
        .iter()
        .filter(|&&id| holds(&items, id) > 0)
        .count()
        <= 3;
    let def = cx.b.item(potion);
    while young && holds(&items, potion) < POTIONS && gold >= def.cost {
        let stack = items
            .iter()
            .position(|s| s.is_some_and(|s| s.id == potion && s.count < def.max_stack));
        let Some(slot) = stack.or_else(|| items.iter().position(Option::is_none)) else {
            break;
        };
        let count = items[slot].map_or(0, |s| s.count) + 1;
        items[slot] = Some(ItemSlot { id: potion, count });
        gold -= def.cost;
        cmds.push(Command::Act(Action::Buy(potion)));
    }
    gold
}

/// Drinks a Health Potion when hurt, outside the fountain, if not drinking one already.
fn drink(cx: &Ctx, plan: &mut Plan) {
    let drinking = cx.has_status(|k| matches!(k, StatusKind::HealOverTime { .. }));
    let me = &cx.obs.me;
    if cx.hp_frac() < POTION_HP
        && !drinking
        && !cx.in_fountain()
        && holds(&me.items, ItemId::HealthPotion) > 0
    {
        plan.acts.push(Action::UsePotion);
    }
}

/// The bushes `seat` wards, each with the walkable point inside it nearest its centre:
/// for a laner those beside its lane, for the support those along the river, for the
/// jungler none. Bush centres often sit where several cells are equally near; the one
/// nearer the team's fountain wins, then the first as the team sees the map (see
/// `ties::side_point_key`), so mirror seats get mirror-image spots.
fn ward_spots(map: &MapData, seat: Seat) -> Vec<(BushId, Vec2)> {
    let team = seat.team();
    let home = map.fountains[team.index()];
    let lane = laner::lane(seat.role());
    let wanted = |p: Vec2| match (seat.role(), lane) {
        (_, Some(lane)) => {
            let pts = &map.lanes[team.index()][lane.index()];
            pts.windows(2)
                .any(|w| p.distance_to_segment(w[0], w[1]) <= laner::LANE_BUSH_DIST)
        }
        (Role::Support, None) => support::by_river(p),
        _ => false,
    };
    let cell = crate::map::CELL;
    let mut spots = Vec::new();
    for bush in &map.bushes {
        let n = bush.polygon.len().max(1) as f32;
        let centre = bush.polygon.iter().fold(Vec2::ZERO, |s, &p| s + p) * (1.0 / n);
        let (mut lo, mut hi) = (centre, centre);
        for p in &bush.polygon {
            lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
            hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
        }
        let key = |c: Vec2| {
            let (d, h) = (c.distance(centre), c.distance(home));
            (d, h, ties::side_point_key(team, c))
        };
        let mut best: Option<Vec2> = None;
        let mut y = (lo.y / cell).floor() * cell + cell / 2.0;
        while y <= hi.y {
            let mut x = (lo.x / cell).floor() * cell + cell / 2.0;
            while x <= hi.x {
                let c = Vec2::new(x, y);
                let inside = map.grid.bush_at(c) == Some(bush.id) && map.grid.is_walkable(c);
                if inside && best.is_none_or(|b| key(c) < key(b)) {
                    best = Some(c);
                }
                x += cell;
            }
            y += cell;
        }
        if let Some(p) = best.filter(|&p| wanted(p)) {
            spots.push((bush.id, p));
        }
    }
    spots
}

/// The ward spot among `spots` nearest `from`; exact ties go as `team` sees the map
/// (see `ties::side_point_key`), so mirror seats at mirror-image points choose
/// mirror-image spots.
fn nearest_spot<'a>(
    team: Team,
    from: Vec2,
    spots: impl Iterator<Item = &'a (BushId, Vec2)>,
) -> Option<&'a (BushId, Vec2)> {
    spots.min_by(|(_, a), (_, b)| {
        let tie = || ties::side_point_key(team, *a).cmp(&ties::side_point_key(team, *b));
        a.distance(from).total_cmp(&b.distance(from)).then_with(tie)
    })
}

/// Plays a match with every seat a `ScriptedBot` until it has an outcome (at the
/// latest the time cap). Each seat decides every `decide_every_ticks` ticks.
pub fn run_bot_match(config: GameConfig, decide_every_ticks: u32) -> Game {
    run_bot_match_with(config, decide_every_ticks, &mut |_| {})
}

/// Like `run_bot_match`, showing the game to `on_tick` after every tick.
pub fn run_bot_match_with(
    config: GameConfig,
    decide_every_ticks: u32,
    on_tick: &mut dyn FnMut(&Game),
) -> Game {
    let mut game = Game::new(config);
    let mut seats = BotSeats::new(&game, decide_every_ticks);
    while game.outcome.is_none() {
        seats.decide(&mut game);
        game.tick();
        on_tick(&game);
    }
    game
}

/// The ten bots of a match, when each last observed, and what they issued.
pub(crate) struct BotSeats {
    bots: Vec<ScriptedBot>,
    every: u32,
    since: [Tick; 10],
    /// Commands issued per seat.
    pub issued: [u32; 10],
    /// Every rejected command: when, by whom, and why.
    pub rejects: Vec<(Tick, Seat, Command, Reject)>,
}

impl BotSeats {
    pub(crate) fn new(game: &Game, decide_every_ticks: u32) -> BotSeats {
        let config = &game.config;
        BotSeats {
            bots: Seat::ALL
                .map(|s| ScriptedBot::with_balance(s, config.seed, Arc::clone(&config.balance)))
                .into(),
            every: decide_every_ticks.max(1),
            since: [0; 10],
            issued: [0; 10],
            rejects: Vec::new(),
        }
    }

    /// The seats due on this tick decide and their commands are issued. Every due seat
    /// observes before any of them acts, so none sees what another did this tick.
    pub(crate) fn decide(&mut self, game: &mut Game) {
        let now = game.tick;
        let observed: Vec<SeatObservation> = Seat::ALL
            .into_iter()
            .filter(|&s| due(s, now, self.every))
            .map(|s| game.observe(s, self.since[s.0 as usize]))
            .collect();
        let map = Arc::clone(&game.map);
        for obs in observed {
            let i = obs.seat.0 as usize;
            self.since[i] = obs.tick;
            for cmd in self.bots[i].decide(&obs, &map) {
                self.issued[i] += 1;
                if let Err(reason) = game.issue_observed(obs.seat, cmd.clone()) {
                    self.rejects.push((now, obs.seat, cmd, reason));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::ItemSlot;
    use crate::map::{StructureKind, TowerTier};
    use crate::math::Vec2;
    use crate::types::{Lane, Role, TICKS_PER_SEC, Team, secs};
    use std::sync::OnceLock;

    /// Bots decide every half second, the default `moba run` (Task 16) will use.
    const EVERY: u32 = 10;
    /// The recorded match runs well past Titan's first spawn at 20:00, which junglers
    /// call once they reach level 11.
    const RECORD_SECS: u32 = 1800;
    /// The early game most checks cover.
    const FIFTEEN_MIN: usize = 900;

    /// One seat at one moment of the recorded game.
    #[derive(Clone, Copy, Debug)]
    struct Sample {
        pos: Vec2,
        alive: bool,
        gold: f32,
        skill_points: u8,
        items: [Option<ItemSlot>; 6],
    }

    /// The first `RECORD_SECS` of a default bot match (all of it, if it ends sooner),
    /// sampled every second.
    struct Recording {
        /// `samples[s][seat]`: the seat at `s` seconds.
        samples: Vec<[Sample; 10]>,
        /// Per team: the second by which a camp in its jungle was first cleared.
        first_clear_secs: [Option<usize>; 2],
        /// Per team: the tick of its first Objective ping at the Titan pit, and the
        /// first tick one of its champions held `TakeObjective(Titan)`.
        titan_called: [Option<Tick>; 2],
        titan_taken: [Option<Tick>; 2],
        /// Commands issued and rejected over the whole recording.
        issued: [u32; 10],
        rejects: Vec<(Tick, Seat, Command, Reject)>,
    }

    /// Played once and shared by the tests that read it.
    fn recording() -> &'static Recording {
        static RECORDING: OnceLock<Recording> = OnceLock::new();
        RECORDING.get_or_init(|| record(RECORD_SECS))
    }

    fn record(secs_to_play: u32) -> Recording {
        let mut game = Game::new(GameConfig::default());
        let mut seats = BotSeats::new(&game, EVERY);
        let first_spawn = secs(game.balance().jungle.camp_first_spawn_secs);
        let mut samples = Vec::new();
        let mut first_clear_secs = [None; 2];
        let mut titan_taken = [None; 2];
        loop {
            for seat in Seat::ALL {
                let taking = game.champion_state(seat).order
                    == StandingOrder::TakeObjective(Objective::Titan);
                let first = &mut titan_taken[seat.team().index()];
                if taking && first.is_none() {
                    *first = Some(game.tick);
                }
            }
            if game.tick.is_multiple_of(TICKS_PER_SEC) {
                let s = samples.len();
                samples.push(Seat::ALL.map(|seat| {
                    let u = game.champion(seat);
                    let c = game.champion_state(seat);
                    Sample {
                        pos: u.pos,
                        alive: u.alive,
                        gold: c.gold,
                        skill_points: c.skill_points,
                        items: c.items,
                    }
                }));
                for (camp, spec) in game.map.camps.iter().enumerate() {
                    // A respawn is scheduled once the last monster of a spawned camp dies.
                    let cleared = game.jungle.camp_spawn_at[camp].is_some_and(|t| t > first_spawn);
                    let first = &mut first_clear_secs[spec.side.index()];
                    if cleared && first.is_none() {
                        *first = Some(s);
                    }
                }
                if s as u32 == secs_to_play {
                    break;
                }
            }
            if game.outcome.is_some() {
                break;
            }
            seats.decide(&mut game);
            game.tick();
        }
        let mut titan_called = [None; 2];
        let pit = game.map.pit(Objective::Titan);
        for p in &game.pings {
            let first = &mut titan_called[p.seat.team().index()];
            let at_titan = p.kind == PingKind::Objective && p.pos.distance(pit) <= CALL_PIT_RADIUS;
            if at_titan && first.is_none() {
                *first = Some(p.tick);
            }
        }
        Recording {
            samples,
            first_clear_secs,
            titan_called,
            titan_taken,
            issued: seats.issued,
            rejects: seats.rejects,
        }
    }

    fn laners() -> impl Iterator<Item = (Seat, Lane)> {
        Seat::ALL.into_iter().filter_map(|s| match s.role() {
            Role::Top => Some((s, Lane::Top)),
            Role::Mid => Some((s, Lane::Mid)),
            Role::Bot => Some((s, Lane::Bot)),
            Role::Jungle | Role::Support => None,
        })
    }

    /// Distance along `lane` to its point nearest `p`, and how far `p` is from it.
    fn on_lane(lane: &[Vec2], p: Vec2) -> (f32, f32) {
        let (mut best, mut walked) = ((0.0, f32::INFINITY), 0.0);
        for w in lane.windows(2) {
            let d = p.distance_to_segment(w[0], w[1]);
            if d < best.1 {
                let ab = w[1] - w[0];
                let t = ((p - w[0]).dot(ab) / ab.length_sq()).clamp(0.0, 1.0);
                best = (walked + ab.length() * t, d);
            }
            walked += w[0].distance(w[1]);
        }
        best
    }

    #[test]
    fn bot_rng_uses_the_documented_domain() {
        let mut expected = Rng::new(derive_seed(7, "moba/bot/3"));
        // A new bot draws its first thresholds.
        expected.next_f32();
        expected.next_f32();
        assert_eq!(ScriptedBot::new(Seat(3), 7).rng, expected);
    }

    #[test]
    fn laners_reach_lane_by_90s() {
        let r = recording();
        let map = MapData::standard();
        for (seat, lane) in laners() {
            let team = seat.team();
            let pts = &map.lanes[team.index()][lane.index()];
            let outer = map.structures.iter().find(|s| {
                s.team == team
                    && s.kind
                        == StructureKind::Tower {
                            lane,
                            tier: TowerTier::Outer,
                        }
            });
            let (outer_at, _) = on_lane(pts, outer.unwrap().pos);
            let me = r.samples[90][seat.0 as usize];
            let (at, off) = on_lane(pts, me.pos);
            assert!(me.alive, "{seat:?}");
            assert!(
                off < 800.0,
                "{seat:?} is {off} from its lane at {:?}",
                me.pos
            );
            assert!(
                at > outer_at - 1000.0,
                "{seat:?} is {} behind its outer tower",
                outer_at - at
            );
        }
    }

    #[test]
    fn jungler_clears_first_camp_by_150s() {
        let r = recording();
        for team in Team::ALL {
            let cleared = r.first_clear_secs[team.index()];
            assert!(cleared.is_some_and(|s| s <= 150), "{team:?}: {cleared:?}");
        }
    }

    #[test]
    fn support_stays_near_bot_laner() {
        let r = recording();
        for team in Team::ALL {
            let (bot, support) = (Seat::of(team, Role::Bot), Seat::of(team, Role::Support));
            let mut gaps: Vec<f32> = r.samples[120..=600]
                .iter()
                .map(|s| (s[bot.0 as usize], s[support.0 as usize]))
                .filter(|(b, s)| b.alive && s.alive)
                .map(|(b, s)| b.pos.distance(s.pos))
                .collect();
            gaps.sort_by(f32::total_cmp);
            let median = gaps[gaps.len() / 2];
            assert!(median < 1200.0, "{team:?}: median {median}");
        }
    }

    #[test]
    fn bots_spend_gold_by_10min() {
        let r = recording();
        let b = Balance::default();
        for seat in Seat::ALL {
            let me = r.samples[600][seat.0 as usize];
            let owned = |id: ItemId| me.items.iter().flatten().any(|s| s.id == id);
            let build = build(ChampionKind::for_role(seat.role()));
            assert!(owned(build[0]), "{seat:?}: {:?}", me.items);
            // Not sitting on gold: never far beyond the price of the next item.
            let next = build.iter().find(|&&id| !owned(id)).unwrap();
            let limit = b.item(*next).cost + 800.0;
            assert!(me.gold < limit, "{seat:?}: {} gold, next {next:?}", me.gold);
            // The first big item follows the starter by 15 minutes.
            let later = r.samples[FIFTEEN_MIN][seat.0 as usize];
            let has = later.items.iter().flatten().any(|s| s.id == build[1]);
            assert!(has, "{seat:?} at 15 min: {:?}", later.items);
        }
    }

    #[test]
    fn bots_level_abilities() {
        let r = recording();
        for seat in Seat::ALL {
            let mut unspent = 0;
            for (s, sample) in r.samples[..=FIFTEEN_MIN].iter().enumerate() {
                unspent = if sample[seat.0 as usize].skill_points > 0 {
                    unspent + 1
                } else {
                    0
                };
                assert!(
                    unspent <= 10,
                    "{seat:?} has held a point for {unspent} s at {s} s"
                );
            }
        }
    }

    /// Laners keep one `Push` order for minutes at a time, so a top laner issues
    /// fewer than a hundred commands in a whole match; the floor only makes sure the
    /// rate is measured over a real stream of commands.
    #[test]
    fn bot_reject_rate_under_5pct() {
        let r = recording();
        for seat in Seat::ALL {
            let issued = r.issued[seat.0 as usize];
            let rejected: Vec<_> = r.rejects.iter().filter(|r| r.1 == seat).collect();
            assert!(issued >= 50, "{seat:?} issued only {issued} commands");
            let rate = rejected.len() as f32 / issued as f32;
            assert!(
                rate < 0.05,
                "{seat:?}: {} of {issued} rejected: {:?}",
                rejected.len(),
                &rejected[..rejected.len().min(10)]
            );
        }
    }

    #[test]
    fn bots_take_titan_after_a_call() {
        let r = recording();
        let taken = Team::ALL.into_iter().any(|team| {
            let t = team.index();
            matches!((r.titan_called[t], r.titan_taken[t]), (Some(c), Some(k)) if k >= c)
        });
        assert!(
            taken,
            "Titan called at {:?}, taken at {:?}",
            r.titan_called, r.titan_taken
        );
    }

    /// Three Blue bots fight Ember with `TakeObjective`, after the ping that called them
    /// has lapsed, and one of them is below `JOIN_HP` but above any go-home threshold.
    #[test]
    fn bots_finish_objective_fights_past_the_call() {
        let mut g = crate::testkit::sandbox();
        let pit = g.map.pit(Objective::Ember);
        let ping = Action::Ping {
            pos: pit,
            kind: PingKind::Objective,
        };
        g.issue(Seat(1), Command::Act(ping)).unwrap();
        crate::testkit::run_secs(&mut g, CALL_SECS + 5.0);
        let ember = crate::jungle::spawn_objective(&mut g, Objective::Ember);
        let take = StandingOrder::TakeObjective(Objective::Ember);
        let fighters = [Seat(1), Seat(2), Seat(3)];
        for (k, seat) in fighters.into_iter().enumerate() {
            let at = g
                .map
                .grid
                .nearest_walkable(pit + Vec2::new(-400.0 - 60.0 * k as f32, 0.0));
            crate::testkit::place(&mut g, seat, at);
            g.issue(seat, Command::Order(take.clone())).unwrap();
        }
        let hurt = JOIN_HP - 0.05;
        assert!(hurt > HOME_HP.1);
        let u = g.unit_mut(g.champion_id(Seat(2))).unwrap();
        u.hp = hurt * u.stats.max_hp;
        let mut seats = BotSeats::new(&g, 1);
        for _ in 0..TICKS_PER_SEC {
            seats.decide(&mut g);
            g.tick();
            assert!(g.unit(ember).is_some_and(|u| u.alive));
            for seat in fighters {
                let order = &g.champion_state(seat).order;
                assert_eq!(*order, take, "{seat:?} at tick {}", g.tick);
            }
        }
    }

    /// Bots issue `TakeObjective` only while its objective is alive: Blue gathers at
    /// the Titan pit and calls Titan before it spawns, after it spawns, and after it
    /// dies. (The recorded match, which takes Titan, gets no such order refused either.)
    #[test]
    fn bots_take_an_objective_only_while_it_is_alive() {
        let taking = |o: &StandingOrder| matches!(o, StandingOrder::TakeObjective(_));
        let refused_take =
            |r: &(Tick, Seat, Command, Reject)| matches!(&r.2, Command::Order(o) if taking(o));
        assert!(!recording().rejects.iter().any(refused_take));

        let mut g = crate::testkit::sandbox();
        let pit = g.map.pit(Objective::Titan);
        let blue: Vec<Seat> = Seat::ALL
            .into_iter()
            .filter(|s| s.team() == Team::Blue)
            .collect();
        for (k, &seat) in blue.iter().enumerate() {
            let at = g
                .map
                .grid
                .nearest_walkable(pit + Vec2::new(-500.0, -300.0 + 150.0 * k as f32));
            crate::testkit::place(&mut g, seat, at);
        }
        let call = |g: &mut Game| {
            let ping = Action::Ping {
                pos: pit,
                kind: PingKind::Objective,
            };
            g.issue(Seat::of(Team::Blue, Role::Jungle), Command::Act(ping))
                .unwrap();
        };
        let mut seats = BotSeats::new(&g, 1);
        // Runs the bots for `ticks` ticks; whether any Blue champion took the order.
        let mut play = |g: &mut Game, ticks: u32| {
            let mut took = false;
            for _ in 0..ticks {
                seats.decide(g);
                took |= blue.iter().any(|&s| taking(&g.champion_state(s).order));
                g.tick();
            }
            assert!(
                !seats.rejects.iter().any(refused_take),
                "{:?}",
                seats.rejects
            );
            took
        };
        call(&mut g);
        assert!(!play(&mut g, secs(3.0)), "Titan has not spawned");
        let titan = crate::jungle::spawn_objective(&mut g, Objective::Titan);
        call(&mut g);
        assert!(play(&mut g, secs(3.0)), "Titan is up");
        g.apply_damage(titan, 1e6, crate::stats::DamageType::True, None);
        g.tick();
        call(&mut g);
        assert!(!play(&mut g, secs(3.0)), "Titan is dead");
    }

    /// Titan is up and each team's jungler is level 1, far below the level it calls
    /// Titan at: it calls anyway while its team leads on the public score, and not on
    /// a tie.
    #[test]
    fn jungler_ahead_on_score_calls_titan_early() {
        let cases = [(1, 0, true), (0, 1, true), (0, 0, false)];
        for (team, (kills, structures, calls)) in
            Team::ALL.into_iter().flat_map(|t| cases.map(|c| (t, c)))
        {
            let jungler = Seat::of(team, Role::Jungle);
            let mut g = crate::testkit::sandbox();
            crate::jungle::spawn_objective(&mut g, Objective::Titan);
            let ahead = &mut g.teams[team.index()];
            (ahead.kills, ahead.structures_destroyed) = (kills, structures);
            assert_eq!(g.champion_state(jungler).level, 1);
            let mut seats = BotSeats::new(&g, 1);
            for _ in 0..secs(jungler::CALL_DELAY_SECS + 1.0) {
                seats.decide(&mut g);
                g.tick();
            }
            let pit = g.map.pit(Objective::Titan);
            let called = g.pings.iter().any(|p| {
                p.seat == jungler
                    && p.kind == PingKind::Objective
                    && p.pos.distance(pit) <= CALL_PIT_RADIUS
            });
            assert_eq!(
                called, calls,
                "{team:?} kills {kills}, structures {structures}"
            );
        }
    }

    /// While Blue holds the Titan blessing its laners, jungler, and support (whose bot
    /// laner is still in the fountain) push mid lane; Red, without it, keeps to its own
    /// lanes and its support farms bot.
    #[test]
    fn blessed_team_pushes_mid_together() {
        let mut g = crate::testkit::sandbox();
        let expires_at = g.tick + secs(g.balance().jungle.titan_blessing_secs);
        for seat in Seat::ALL.into_iter().filter(|s| s.team() == Team::Blue) {
            let id = g.champion_id(seat);
            g.unit_mut(id).unwrap().statuses.push(crate::unit::Status {
                kind: StatusKind::TitanBlessing(crate::stats::StatMods::default()),
                expires_at,
                source: None,
            });
        }
        let mut seats = BotSeats::new(&g, 1);
        seats.decide(&mut g);
        for seat in Seat::ALL {
            let order = &g.champion_state(seat).order;
            let blessed = seat.team() == Team::Blue;
            match (seat.role(), laner::lane(seat.role())) {
                (Role::Support, _) if !blessed => {
                    assert_eq!(*order, StandingOrder::Farm(Lane::Bot), "{seat:?}");
                }
                _ if blessed => {
                    assert_eq!(*order, StandingOrder::Push(Lane::Mid), "{seat:?}");
                }
                (_, Some(lane)) => assert_eq!(*order, StandingOrder::Push(lane), "{seat:?}"),
                (_, None) => assert!(
                    !matches!(order, StandingOrder::Push(_)),
                    "{seat:?}: {order:?}"
                ),
            }
        }
    }

    /// Titan is called, but only Blue's mid at the pit and its support can join: the
    /// others are too hurt. Four are needed, so mid does not wait at the pit.
    #[test]
    fn bots_skip_a_gather_that_cannot_complete() {
        let mut g = crate::testkit::sandbox();
        crate::jungle::spawn_objective(&mut g, Objective::Titan);
        let pit = g.map.pit(Objective::Titan);
        let ping = Action::Ping {
            pos: pit,
            kind: PingKind::Objective,
        };
        g.issue(Seat(1), Command::Act(ping)).unwrap();
        let mid = Seat::of(Team::Blue, Role::Mid);
        let at = g.map.grid.nearest_walkable(pit + Vec2::new(-600.0, 0.0));
        crate::testkit::place(&mut g, mid, at);
        for role in [Role::Top, Role::Jungle, Role::Bot] {
            let u = g
                .unit_mut(g.champion_id(Seat::of(Team::Blue, role)))
                .unwrap();
            u.hp = (JOIN_HP - 0.2) * u.stats.max_hp;
        }
        let mut seats = BotSeats::new(&g, 1);
        seats.decide(&mut g);
        let order = &g.champion_state(mid).order;
        assert!(
            !matches!(order, StandingOrder::Hold | StandingOrder::MoveTo(_)),
            "{order:?}"
        );
    }

    /// Blue's jungler calls Titan; `secs_left` before the call lapses, Blue's mid, top,
    /// and jungler stand at the pit and its bot laner, healthy, in the fountain (its
    /// support is too hurt to join). Returns the order mid's bot gives.
    fn gather_order(secs_left: f32) -> StandingOrder {
        let mut g = crate::testkit::sandbox();
        crate::jungle::spawn_objective(&mut g, Objective::Titan);
        let pit = g.map.pit(Objective::Titan);
        let ping = Action::Ping {
            pos: pit,
            kind: PingKind::Objective,
        };
        g.issue(Seat::of(Team::Blue, Role::Jungle), Command::Act(ping))
            .unwrap();
        g.advance(secs(CALL_SECS - secs_left));
        for (k, role) in [Role::Mid, Role::Top, Role::Jungle].into_iter().enumerate() {
            let at = pit + Vec2::new(-600.0, -150.0 + 150.0 * k as f32);
            let at = g.map.grid.nearest_walkable(at);
            crate::testkit::place(&mut g, Seat::of(Team::Blue, role), at);
        }
        let support = g.champion_id(Seat::of(Team::Blue, Role::Support));
        let u = g.unit_mut(support).unwrap();
        u.hp = (JOIN_HP - 0.2) * u.stats.max_hp;
        let mid = Seat::of(Team::Blue, Role::Mid);
        let mut seats = BotSeats::new(&g, 1);
        seats.decide(&mut g);
        g.champion_state(mid).order.clone()
    }

    /// Four are needed for Titan. With the call young, the bot laner in the fountain
    /// can walk to the pit in time, so mid waits there; with 5 s left it cannot, so mid
    /// does not wait for it.
    #[test]
    fn bots_count_only_allies_who_can_reach_the_pit_before_the_call_lapses() {
        assert_eq!(gather_order(CALL_SECS - 1.0), StandingOrder::Hold);
        let late = gather_order(5.0);
        assert!(
            !matches!(late, StandingOrder::Hold | StandingOrder::MoveTo(_)),
            "{late:?}"
        );
    }

    /// One bot deciding for `seat` and its commands issued, as `BotSeats` does.
    fn decide_as(bot: &mut ScriptedBot, g: &mut Game, seat: Seat) {
        let obs = g.observe(seat, 0);
        let map = Arc::clone(&g.map);
        for cmd in bot.decide(&obs, &map) {
            let _ = g.issue_observed(seat, cmd);
        }
    }

    /// A hurt bot recalls; the recall is cut short by damage, then a second one
    /// completes. Only the completed recall draws new go-home thresholds.
    #[test]
    fn bot_draws_new_thresholds_when_a_recall_completes() {
        let mut g = crate::testkit::sandbox();
        let seat = Seat::of(Team::Blue, Role::Top);
        crate::testkit::place(&mut g, seat, crate::testkit::open_point(0));
        let id = g.champion_id(seat);
        let u = g.unit_mut(id).unwrap();
        u.hp = (HOME_HP.0 - 0.1) * u.stats.max_hp;
        let mut bot = ScriptedBot::with_balance(seat, g.config.seed, Arc::clone(&g.config.balance));
        let drawn = |bot: &ScriptedBot| (bot.home_hp, bot.rich_extra);
        let first = drawn(&bot);
        let recalling = |g: &Game| g.champion_state(seat).recall_done_at.is_some();
        decide_as(&mut bot, &mut g, seat);
        assert!(recalling(&g));
        assert_eq!(drawn(&bot), first, "issued, not completed");
        g.apply_damage(id, 1.0, crate::stats::DamageType::True, None);
        g.tick();
        assert!(!recalling(&g));
        for _ in 0..secs(1.0) {
            decide_as(&mut bot, &mut g, seat);
            g.tick();
        }
        assert_eq!(drawn(&bot), first, "cut short");
        assert!(recalling(&g), "recalling again");
        while recalling(&g) {
            g.tick();
        }
        decide_as(&mut bot, &mut g, seat);
        assert_ne!(drawn(&bot), first, "completed");
    }

    #[test]
    fn bot_match_is_deterministic_and_ends_at_the_cap() {
        let config = || GameConfig {
            seed: 7,
            max_game_secs: 120,
            ..GameConfig::default()
        };
        let a = run_bot_match(config(), EVERY);
        let b = run_bot_match(config(), EVERY);
        let outcome = a.outcome.unwrap();
        assert_eq!(outcome.reason, crate::game::EndReason::TimeCap);
        assert_eq!(a.tick, secs(120.0));
        assert_eq!(a.state_hash(), b.state_hash());
        assert_eq!(a.events, b.events);
    }

    #[test]
    fn on_tick_sees_every_tick() {
        let config = GameConfig {
            seed: 1,
            max_game_secs: 5,
            ..GameConfig::default()
        };
        let mut ticks = Vec::new();
        let g = run_bot_match_with(config, EVERY, &mut |g| ticks.push(g.tick));
        assert_eq!(g.tick, secs(5.0));
        assert_eq!(ticks, (1..=g.tick).collect::<Vec<_>>());
    }

    #[test]
    fn mirror_seats_decide_on_the_same_tick() {
        for every in [1, 3, 10, 40] {
            for tick in 0..2 * every {
                for seat in &Seat::ALL[..5] {
                    let mirror = Seat(seat.0 + 5);
                    assert_eq!(due(*seat, tick, every), due(mirror, tick, every));
                }
            }
            // Every seat decides once per period.
            for seat in Seat::ALL {
                assert_eq!((0..every).filter(|&t| due(seat, t, every)).count(), 1);
            }
        }
    }

    /// Most bush centres sit on a cell corner or edge, so several cells are nearest
    /// them; each seat must pick the mirror image of its counterpart's spot, or one
    /// support walks farther to ward than the other in every game.
    #[test]
    fn mirror_seats_ward_mirrored_spots() {
        let map = MapData::standard();
        for role in Role::ALL {
            let spots = |team: Team, mirrored: bool| {
                let mut pts: Vec<(f32, f32)> = ward_spots(&map, Seat::of(team, role))
                    .into_iter()
                    .map(|(_, p)| if mirrored { crate::map::mirror(p) } else { p })
                    .map(|p| (p.x, p.y))
                    .collect();
                pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
                pts
            };
            assert_eq!(spots(Team::Blue, true), spots(Team::Red, false), "{role:?}");
        }
    }

    /// Where `seat`'s bot, alone at `p` early in a sandbox game, places a ward or walks
    /// to place one.
    fn ward_choice(seat: Seat, p: Vec2) -> Option<Vec2> {
        let mut g = crate::testkit::sandbox();
        crate::testkit::place(&mut g, seat, p);
        let map = Arc::clone(&g.map);
        let cmds = ScriptedBot::new(seat, 0).decide(&g.observe(seat, 0), &map);
        cmds.into_iter().find_map(|c| match c {
            Command::Act(Action::PlaceWard { pos, .. }) => Some(pos),
            Command::Order(StandingOrder::MoveTo(pos)) => Some(pos),
            _ => None,
        })
    }

    /// Halfway between two of a seat's ward spots both lie in reach (or both within a
    /// ward trip), equally far: the mirror seat at the mirror point must choose the
    /// mirror-image spot, or one side's support and laners ward differently.
    #[test]
    fn mirror_seats_choose_mirrored_ward_spots() {
        let map = MapData::standard();
        let mirror = crate::map::mirror;
        let mut tied = 0;
        for role in [Role::Top, Role::Mid, Role::Bot, Role::Support] {
            let (blue, red) = (Seat::of(Team::Blue, role), Seat::of(Team::Red, role));
            let spots = ward_spots(&map, blue);
            for (i, &(_, a)) in spots.iter().enumerate() {
                for &(_, b) in &spots[i + 1..] {
                    let p = (a + b) * 0.5;
                    if a.distance(b) > 2.0 * support::WARD_TRIP_RADIUS || !map.grid.is_walkable(p) {
                        continue;
                    }
                    let Some(chosen) = ward_choice(blue, p) else {
                        continue;
                    };
                    let mirrored = ward_choice(red, mirror(p)).map(mirror);
                    assert_eq!(mirrored, Some(chosen), "{role:?} at {p:?}");
                    tied += usize::from(chosen == a || chosen == b);
                }
            }
        }
        assert!(tied >= 2, "{tied} tied choices");
    }

    /// A jungler clearing a camp from halfway between two of its monsters casts its
    /// enemy-targeted abilities on the same one in every game (observed ids are keyed
    /// by the seed and differ by team), and the mirror jungler on the mirror-image one.
    #[test]
    fn jungler_breaks_ties_between_camp_monsters_alike_for_both_teams() {
        let mut b = Balance::default();
        b.jungle.camp_first_spawn_secs = 0.0;
        let b = Arc::new(b);
        let map = MapData::standard();
        let mirror = crate::map::mirror;
        // A Blue camp with two monsters whose midpoint is open ground.
        let (camp, mid) = (map.camps.iter().filter(|c| c.side == Team::Blue))
            .find_map(|c| {
                let [a, b, ..] = c.monster_offsets[..] else {
                    return None;
                };
                let mid = c.pos + (a + b) * 0.5;
                map.grid.is_walkable(mid).then_some((c.id, mid))
            })
            .expect("a camp with two monsters");
        let chosen = |team: Team, seed: u64| {
            let mut g = Game::new(GameConfig {
                balance: Arc::clone(&b),
                ..GameConfig::sandbox(seed)
            });
            let side = |p: Vec2| match team {
                Team::Blue => p,
                Team::Red => mirror(p),
            };
            let camp = (g.map.camps.iter())
                .find(|c| c.side == team && c.pos == side(map.camps[usize::from(camp.0)].pos))
                .unwrap()
                .id;
            crate::jungle::spawn_camp(&mut g, camp);
            let jungler = Seat::of(team, Role::Jungle);
            crate::testkit::place(&mut g, jungler, side(mid));
            crate::testkit::learn_all(&mut g, jungler);
            g.issue(jungler, Command::Order(StandingOrder::ClearCamp(camp)))
                .unwrap();
            let obs = g.observe(jungler, 0);
            let mut bot = ScriptedBot::with_balance(jungler, seed, Arc::clone(&b));
            let target = bot.decide(&obs, &map).into_iter().find_map(|c| match c {
                Command::Act(Action::Cast {
                    target: crate::orders::CastTarget::Unit(id),
                    ..
                }) => Some(id),
                _ => None,
            });
            let target = target.expect("casts on a monster");
            side(obs.units.iter().find(|u| u.id == target).unwrap().pos)
        };
        let first = chosen(Team::Blue, 0);
        for seed in 0..8 {
            for team in Team::ALL {
                assert_eq!(chosen(team, seed), first, "{team:?} seed {seed}");
            }
        }
    }

    /// A support walking back to its bot laner passes within ward-trip range of its
    /// river bush, which lies behind a wall: the way there first leads away from it.
    /// It must not start the trip, give it up, and start it again every decision; it
    /// reaches its bot laner.
    #[test]
    fn support_does_not_stall_at_a_bush_behind_a_wall() {
        for team in Team::ALL {
            let mut g = crate::testkit::sandbox();
            let at = |p: Vec2| match team {
                Team::Blue => p,
                Team::Red => crate::map::mirror(p),
            };
            let (support, carry) = (Seat::of(team, Role::Support), Seat::of(team, Role::Bot));
            crate::testkit::place(&mut g, carry, at(Vec2::new(10400.0, 1050.0)));
            crate::testkit::place(&mut g, support, at(Vec2::new(7250.0, 1050.0)));
            let mut bot = ScriptedBot::new(support, 0);
            let map = Arc::clone(&g.map);
            for _ in 0..secs(20.0) {
                if g.tick.is_multiple_of(EVERY) {
                    for cmd in bot.decide(&g.observe(support, 0), &map) {
                        g.issue_observed(support, cmd).unwrap();
                    }
                }
                g.tick();
            }
            let gap = g.champion(support).pos.distance(g.champion(carry).pos);
            assert!(gap < 1200.0, "{team:?}: {gap} from its bot laner");
        }
    }

    /// Wall-clock benchmark, kept out of CI. Run locally with
    /// `cargo test --release -p moba-core bench_bot_match -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_bot_match() {
        let start = std::time::Instant::now();
        let g = run_bot_match(GameConfig::default(), EVERY);
        let wall = start.elapsed().as_secs_f64();
        let outcome = g.outcome.unwrap();
        println!(
            "one bot match: {wall:.2} s wall clock for {:.0} s of game ({:.1} us per tick)",
            g.game_secs(),
            wall * 1e6 / f64::from(g.tick)
        );
        println!(
            "{:?} by {:?}; kills {} / {}; structures destroyed {} / {}",
            outcome.winner,
            outcome.reason,
            g.teams[0].kills,
            g.teams[1].kills,
            g.teams[0].structures_destroyed,
            g.teams[1].structures_destroyed
        );
        for o in [Objective::Ember, Objective::Titan] {
            let taken =
                |team| {
                    g.events.iter().filter(|(_, e)| {
                    matches!(e, crate::events::Event::ObjectiveKilled { objective, team: t, .. }
                        if *objective == o && *t == team)
                })
                .count()
                };
            println!("{o:?} taken {} / {}", taken(Team::Blue), taken(Team::Red));
        }
    }
}
