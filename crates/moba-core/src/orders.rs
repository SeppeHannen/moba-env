use crate::abilities::{self, Summoner, Targeting};
use crate::controller;
use crate::game::{Game, Ping};
use crate::items::{self, ItemId};
use crate::jungle;
use crate::map::{CampId, MAP_SIZE, Objective};
use crate::math::Vec2;
use crate::obs_id::{self, TeamIds};
use crate::types::{Lane, Seat, Slot, UnitId};
use crate::unit::Unit;
use crate::vision;

/// What a seat can tell its champion to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Replace the standing order.
    Order(StandingOrder),
    /// Do something now.
    Act(Action),
}

/// Carried out every tick by the controller until replaced or finished (spec section 7.2).
#[derive(Clone, Debug, PartialEq)]
pub enum StandingOrder {
    Hold,
    MoveTo(Vec2),
    /// Attack `target`, casting the abilities in `cast` on it as they come up; `cast`
    /// names each ability at most once.
    AttackUnit {
        target: UnitId,
        cast: Vec<Slot>,
    },
    AttackMove(Vec2),
    Farm(Lane),
    Push(Lane),
    ClearCamp(CampId),
    TakeObjective(Objective),
    Follow(Seat),
    Retreat,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CastTarget {
    None,
    Unit(UnitId),
    Point(Vec2),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WardKind {
    Stealth,
    Sentry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PingKind {
    Danger,
    OnMyWay,
    Assist,
    Objective,
}

/// Immediate actions, validated and applied inside `Game::issue`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Cast { slot: Slot, target: CastTarget },
    Flash(Vec2),
    Smite(UnitId),
    Heal,
    Recall,
    Buy(ItemId),
    Sell(ItemId),
    UsePotion,
    LevelUp(Slot),
    PlaceWard { pos: Vec2, kind: WardKind },
    Ping { pos: Vec2, kind: PingKind },
}

/// Why a command was refused; the champion keeps its previous standing order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reject {
    Dead,
    Disabled,
    InvalidTarget,
    NotVisible,
    OutOfRange,
    OnCooldown,
    NotEnoughMana,
    NotLearned,
    NoSkillPoint,
    CannotLevelYet,
    NotEnoughGold,
    NotInShop,
    InventoryFull,
    NotOwned,
    /// A stealth ward with none of the champion's ward charges left; they recharge
    /// over time (a sentry ward with none held is `NotOwned`).
    NoCharges,
    NotAvailable,
    InvalidPoint,
}

impl Game {
    /// Validates a command for `seat`. Standing orders take effect on the next tick;
    /// re-issuing the current standing order changes nothing. A cast or summoner
    /// spell is paid for at once and resolves at the start of the next tick; a
    /// level-up, a recall's start, and a ping apply at once.
    /// A seat outside `Seat::ALL` is rejected as `InvalidTarget`. A dead champion may
    /// only buy, sell, level up, and ping; anything else answers `Dead`.
    /// Unit ids here are internal ids, for engine code and its tests; bots and the
    /// harness use `issue_observed` with the ids their observations show.
    pub fn issue(&mut self, seat: Seat, cmd: Command) -> Result<(), Reject> {
        if !Seat::ALL.contains(&seat) {
            return Err(Reject::InvalidTarget);
        }
        let while_dead = matches!(
            cmd,
            Command::Act(
                Action::Buy(_) | Action::Sell(_) | Action::LevelUp(_) | Action::Ping { .. }
            )
        );
        if !while_dead && !self.champion(seat).can_act() {
            return Err(Reject::Dead);
        }
        match cmd {
            Command::Order(order) => self.set_order(seat, order),
            Command::Act(Action::Cast { slot, target }) => {
                abilities::cast(self, seat, slot, target)
            }
            Command::Act(Action::LevelUp(slot)) => abilities::level_up(self, seat, slot),
            Command::Act(Action::Flash(to)) => {
                abilities::cast_summoner(self, seat, Summoner::Flash, CastTarget::Point(to))
            }
            Command::Act(Action::Smite(target)) => {
                abilities::cast_summoner(self, seat, Summoner::Smite, CastTarget::Unit(target))
            }
            Command::Act(Action::Heal) => {
                abilities::cast_summoner(self, seat, Summoner::Heal, CastTarget::None)
            }
            Command::Act(Action::Recall) => controller::start_recall(self, seat),
            Command::Act(Action::Buy(item)) => items::buy(self, seat, item),
            Command::Act(Action::Sell(item)) => items::sell(self, seat, item),
            Command::Act(Action::UsePotion) => items::use_potion(self, seat),
            Command::Act(Action::PlaceWard { pos, kind }) => {
                vision::place_ward(self, seat, pos, kind)
            }
            Command::Act(Action::Ping { pos, kind }) => self.ping(seat, pos, kind),
        }
    }

    /// `issue` with unit ids as `seat`'s team observes them (`Game::observe`): the
    /// only way bots and the harness command a champion. An id naming no unit the
    /// team sees is refused as `NotVisible`, as `issue` refuses a hidden unit.
    pub fn issue_observed(&mut self, seat: Seat, cmd: Command) -> Result<(), Reject> {
        let ids = TeamIds::new(self, seat.team());
        let cmd = obs_id::map_command(cmd, |id| ids.internal(id));
        self.issue(seat, cmd)
    }

    /// Replacing the order cancels any attack windup and any recall, and makes the
    /// controller plan a new path on the next tick, regardless of the automatic
    /// re-path throttle. Points must be finite (`InvalidPoint`). An `AttackUnit` cast
    /// list must name each ability at most once, so at most four (`InvalidTarget`,
    /// checked first, so a long list costs nothing); its target must be one the seat's
    /// team sees (`NotVisible`, whether it is hidden, dead, removed or never existed),
    /// then a living unit of another team that every listed ability can be cast on
    /// (`InvalidTarget`; see `cast_list_fits`). A camp
    /// must exist, a `TakeObjective` objective must be alive (whether it is, is
    /// public), and `Follow` needs another living champion of the seat's team
    /// (`InvalidTarget`).
    fn set_order(&mut self, seat: Seat, order: StandingOrder) -> Result<(), Reject> {
        if self.config.player_controls {
            match &order {
                StandingOrder::Hold | StandingOrder::MoveTo(_) | StandingOrder::AttackMove(_) => {}
                StandingOrder::AttackUnit { cast, .. } if cast.is_empty() => {}
                _ => return Err(Reject::InvalidTarget),
            }
        }
        let me = self.champion(seat);
        match &order {
            StandingOrder::Hold
            | StandingOrder::Farm(_)
            | StandingOrder::Push(_)
            | StandingOrder::Retreat => {}
            StandingOrder::MoveTo(p) | StandingOrder::AttackMove(p) => {
                if !(p.x.is_finite() && p.y.is_finite()) {
                    return Err(Reject::InvalidPoint);
                }
            }
            StandingOrder::AttackUnit { target, cast } => {
                let repeats = |i: usize| cast[..i].contains(&cast[i]);
                if cast.len() > 4 || (0..cast.len()).any(repeats) {
                    return Err(Reject::InvalidTarget);
                }
                let t = vision::visible_unit(self, seat.team(), *target)?;
                if !t.alive || t.team == me.team || !self.cast_list_fits(seat, t, cast) {
                    return Err(Reject::InvalidTarget);
                }
            }
            StandingOrder::ClearCamp(camp) => {
                if usize::from(camp.0) >= self.map.camps.len() {
                    return Err(Reject::InvalidTarget);
                }
            }
            StandingOrder::TakeObjective(o) => {
                jungle::objective_unit(self, *o).ok_or(Reject::InvalidTarget)?;
            }
            StandingOrder::Follow(ally) => {
                let valid = Seat::ALL.contains(ally)
                    && *ally != seat
                    && ally.team() == seat.team()
                    && self.champion(*ally).can_act();
                if !valid {
                    return Err(Reject::InvalidTarget);
                }
            }
        }
        let (id, now) = (me.id, self.tick);
        let seen = match &order {
            StandingOrder::AttackUnit { target, .. } => self.unit(*target).map(|t| (now, t.pos)),
            _ => None,
        };
        let u = self.unit_mut(id).expect("champions are never removed");
        let c = u
            .champion_mut()
            .expect("champion units hold champion state");
        if c.order == order {
            return Ok(());
        }
        c.order = order;
        c.attack_seen = seen;
        c.recall_done_at = None;
        u.attack.cancel(now);
        u.path_goal = None;
        u.repath_at = now;
        Ok(())
    }

    /// Whether every ability in an `AttackUnit` cast list can ever be cast on `target`:
    /// self-cast and point abilities always can, ally-targeted ones never, and
    /// enemy-targeted ones when the target is a unit of the kind they take.
    fn cast_list_fits(&self, seat: Seat, target: &Unit, cast: &[Slot]) -> bool {
        let champ = self.champion_state(seat).champ;
        let abilities = &self.balance().champion(champ).abilities;
        cast.iter()
            .all(|slot| match abilities[slot.index()].targeting {
                Targeting::SelfCast | Targeting::Point => true,
                Targeting::EnemyUnit => target.ability_targetable(),
                Targeting::EnemyChampion => target.champion().is_some(),
                Targeting::AllyChampion | Targeting::OtherAllyChampion => false,
            })
    }

    /// Records a ping for `seat`'s team; the point must be finite and on the map
    /// (`InvalidPoint`).
    fn ping(&mut self, seat: Seat, pos: Vec2, kind: PingKind) -> Result<(), Reject> {
        let on_map = |v: f32| (0.0..=MAP_SIZE).contains(&v);
        if !(on_map(pos.x) && on_map(pos.y)) {
            return Err(Reject::InvalidPoint);
        }
        let tick = self.tick;
        self.pings.push(Ping {
            seat,
            pos,
            kind,
            tick,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::champions::ChampionKind;
    use crate::stats::DamageType;
    use crate::testkit::*;
    use crate::types::{Team, secs};

    fn attack(target: UnitId) -> Command {
        Command::Order(StandingOrder::AttackUnit {
            target,
            cast: vec![],
        })
    }

    #[test]
    fn attack_unknown_dead_or_hidden_target_rejected_alike() {
        let mut g = sandbox();
        let hidden = spawn_dummy(&mut g, Some(Team::Red), open_point(1), 10.0);
        assert!(!vision::is_visible(&g, Team::Blue, hidden));
        let d = spawn_dummy(&mut g, None, open_point(0), 10.0);
        g.apply_damage(d, 100.0, DamageType::True, None);
        g.tick();
        assert!(g.unit(d).is_none(), "dead minions are removed");
        // Blue learns nothing from the reject: a live unit it cannot see, a removed
        // one, and an id that never existed all answer alike.
        for target in [hidden, d, UnitId(999_999)] {
            let got = g.issue(Seat(0), attack(target));
            assert_eq!(got, Err(Reject::NotVisible), "{target:?}");
        }
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }

    #[test]
    fn attack_self_or_ally_rejected() {
        let mut g = sandbox();
        let me = g.champion_id(Seat(0));
        let ally = g.champion_id(Seat(1));
        let ally_tower = g.units[0].id;
        assert_eq!(g.units[0].team, Some(Seat(0).team()));
        for t in [me, ally, ally_tower] {
            assert_eq!(g.issue(Seat(0), attack(t)), Err(Reject::InvalidTarget));
        }
        // An enemy in sight.
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        place(&mut g, Seat(5), p + Vec2::new(300.0, 0.0));
        let enemy = g.champion_id(Seat(5));
        assert_eq!(g.issue(Seat(0), attack(enemy)), Ok(()));
    }

    #[test]
    fn non_finite_move_point_rejected() {
        let mut g = sandbox();
        for p in [Vec2::new(f32::NAN, 100.0), Vec2::new(100.0, f32::INFINITY)] {
            let cmd = Command::Order(StandingOrder::MoveTo(p));
            assert_eq!(g.issue(Seat(0), cmd), Err(Reject::InvalidPoint));
        }
        assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
    }

    #[test]
    fn new_order_targets_validated() {
        let mut g = sandbox();
        let s = Seat(2);
        let refused = [
            (
                StandingOrder::AttackMove(Vec2::new(f32::NAN, 0.0)),
                Reject::InvalidPoint,
            ),
            (StandingOrder::Follow(s), Reject::InvalidTarget),
            (StandingOrder::Follow(Seat(7)), Reject::InvalidTarget),
            (StandingOrder::Follow(Seat(10)), Reject::InvalidTarget),
            (StandingOrder::ClearCamp(CampId(200)), Reject::InvalidTarget),
            // The sandbox spawns no epic objectives.
            (
                StandingOrder::TakeObjective(Objective::Titan),
                Reject::InvalidTarget,
            ),
        ];
        for (order, reject) in refused {
            let got = g.issue(s, Command::Order(order.clone()));
            assert_eq!(got, Err(reject), "{order:?}");
        }
        let id = g.champion_id(Seat(4));
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        g.tick();
        let follow_dead = Command::Order(StandingOrder::Follow(Seat(4)));
        assert_eq!(g.issue(s, follow_dead), Err(Reject::InvalidTarget));
        assert_eq!(g.champion_state(s).order, StandingOrder::Hold);
        let accepted = [
            StandingOrder::AttackMove(Vec2::new(-1e12, 1e12)),
            StandingOrder::Farm(Lane::Mid),
            StandingOrder::Push(Lane::Top),
            StandingOrder::ClearCamp(CampId(0)),
            StandingOrder::Follow(Seat(0)),
            StandingOrder::Retreat,
        ];
        for order in accepted {
            assert_eq!(g.issue(s, Command::Order(order.clone())), Ok(()));
            assert_eq!(g.champion_state(s).order, order);
            // Carrying it out is safe too, whatever the point.
            g.tick();
        }
    }

    /// Whether an epic objective is alive is public, so `TakeObjective` on one that is
    /// dead or not yet spawned is refused, and the champion keeps its order.
    #[test]
    fn take_objective_needs_it_alive_and_keeps_the_order_otherwise() {
        let mut g = Game::new(crate::game::GameConfig {
            spawn_waves: false,
            spawn_jungle: false,
            ..crate::game::GameConfig::default()
        });
        let s = Seat(1);
        let farm = StandingOrder::Farm(Lane::Top);
        g.issue(s, Command::Order(farm.clone())).unwrap();
        g.tick();
        let take = |o| Command::Order(StandingOrder::TakeObjective(o));
        for o in [Objective::Ember, Objective::Titan] {
            assert_eq!(g.issue(s, take(o)), Err(Reject::InvalidTarget), "{o:?}");
            assert_eq!(g.champion_state(s).order, farm);
        }
        let titan = crate::jungle::spawn_objective(&mut g, Objective::Titan);
        assert_eq!(g.issue(s, take(Objective::Titan)), Ok(()));
        g.issue(s, Command::Order(farm.clone())).unwrap();
        g.apply_damage(titan, 1e6, DamageType::True, None);
        g.tick();
        assert_eq!(
            g.issue(s, take(Objective::Titan)),
            Err(Reject::InvalidTarget)
        );
        assert_eq!(g.champion_state(s).order, farm);
    }

    #[test]
    fn attack_cast_list_must_fit_the_target() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(4), p);
        place(&mut g, Seat(5), p + Vec2::new(300.0, 0.0));
        let minion = spawn_dummy(&mut g, Some(Team::Red), p - Vec2::new(300.0, 0.0), 100.0);
        let enemy = g.champion_id(Seat(5));
        let order =
            |target, cast: Vec<Slot>| Command::Order(StandingOrder::AttackUnit { target, cast });
        // Mender: Mend and Bulwark only ever target allies.
        for slot in [Slot::W, Slot::E] {
            let got = g.issue(Seat(4), order(enemy, vec![Slot::Q, slot]));
            assert_eq!(got, Err(Reject::InvalidTarget), "{slot:?}");
        }
        assert_eq!(
            g.issue(Seat(4), order(enemy, vec![Slot::Q, Slot::R])),
            Ok(())
        );
        // Thorn: Hunt needs a champion, Lunge takes any enemy unit.
        place(&mut g, Seat(1), p);
        let got = g.issue(Seat(1), order(minion, vec![Slot::R]));
        assert_eq!(got, Err(Reject::InvalidTarget));
        assert_eq!(
            g.issue(Seat(1), order(minion, vec![Slot::Q, Slot::W])),
            Ok(())
        );
    }

    /// A cast list names each ability at most once, so it holds at most four; a longer
    /// or repeating one is refused before anything else is checked.
    #[test]
    fn attack_cast_list_must_not_repeat_slots() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        place(&mut g, Seat(5), p + Vec2::new(300.0, 0.0));
        let enemy = g.champion_id(Seat(5));
        let order = |cast: Vec<Slot>| {
            Command::Order(StandingOrder::AttackUnit {
                target: enemy,
                cast,
            })
        };
        let all = vec![Slot::Q, Slot::W, Slot::E, Slot::R];
        for cast in [
            vec![Slot::Q, Slot::Q],
            vec![Slot::R; 100_000],
            [all.clone(), all.clone()].concat(),
        ] {
            let len = cast.len();
            assert_eq!(
                g.issue(Seat(0), order(cast)),
                Err(Reject::InvalidTarget),
                "{len}"
            );
            assert_eq!(g.champion_state(Seat(0)).order, StandingOrder::Hold);
        }
        assert_eq!(g.issue(Seat(0), order(all)), Ok(()));
    }

    #[test]
    fn ping_recorded_for_team() {
        let mut g = sandbox();
        g.advance(3);
        let pos = Vec2::new(5000.0, 7000.0);
        let ping = |pos| {
            Command::Act(Action::Ping {
                pos,
                kind: PingKind::Danger,
            })
        };
        assert_eq!(g.issue(Seat(7), ping(pos)), Ok(()));
        let expected = Ping {
            seat: Seat(7),
            pos,
            kind: PingKind::Danger,
            tick: 3,
        };
        assert_eq!(g.pings, vec![expected]);
        // The ping is Red's: the observation filter (Task 14) shows it to Red only.
        assert_eq!(g.pings[0].seat.team(), Team::Red);
        for bad in [
            Vec2::new(f32::NAN, 100.0),
            Vec2::new(100.0, f32::INFINITY),
            Vec2::new(-1.0, 100.0),
            Vec2::new(100.0, 12_001.0),
        ] {
            assert_eq!(g.issue(Seat(7), ping(bad)), Err(Reject::InvalidPoint));
        }
        assert_eq!(g.pings.len(), 1);
    }

    #[test]
    fn dead_champion_command_rules() {
        let mut g = sandbox();
        let s = Seat(1);
        let id = g.champion_id(s);
        place(&mut g, s, open_point(0));
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        g.tick();
        assert!(!g.champion(s).alive);
        let act = |a| Command::Act(a);
        let allowed = [
            act(Action::Buy(ItemId::HealthPotion)),
            act(Action::Sell(ItemId::HealthPotion)),
            act(Action::LevelUp(Slot::Q)),
            act(Action::Ping {
                pos: Vec2::new(6000.0, 6000.0),
                kind: PingKind::OnMyWay,
            }),
        ];
        for cmd in allowed {
            assert_eq!(g.issue(s, cmd.clone()), Ok(()), "{cmd:?}");
        }
        g.issue(s, act(Action::Buy(ItemId::HealthPotion))).unwrap();
        let enemy = g.champion_id(Seat(5));
        let p = Vec2::new(6000.0, 6000.0);
        let orders = [
            StandingOrder::Hold,
            StandingOrder::MoveTo(p),
            StandingOrder::AttackUnit {
                target: enemy,
                cast: vec![],
            },
            StandingOrder::AttackMove(p),
            StandingOrder::Farm(Lane::Bot),
            StandingOrder::Push(Lane::Bot),
            StandingOrder::ClearCamp(CampId(0)),
            StandingOrder::TakeObjective(Objective::Ember),
            StandingOrder::Follow(Seat(0)),
            StandingOrder::Retreat,
        ];
        let actions = [
            Action::Cast {
                slot: Slot::Q,
                target: CastTarget::Unit(enemy),
            },
            Action::Flash(p),
            Action::Smite(enemy),
            Action::Heal,
            Action::Recall,
            Action::UsePotion,
            Action::PlaceWard {
                pos: p,
                kind: WardKind::Stealth,
            },
        ];
        let refused = orders
            .into_iter()
            .map(Command::Order)
            .chain(actions.into_iter().map(Command::Act));
        for cmd in refused {
            assert_eq!(g.issue(s, cmd.clone()), Err(Reject::Dead), "{cmd:?}");
        }
    }

    #[test]
    fn invalid_seat_rejected_without_panic() {
        let mut g = sandbox();
        for seat in [Seat(10), Seat(u8::MAX)] {
            let cmd = Command::Order(StandingOrder::Hold);
            assert_eq!(g.issue(seat, cmd), Err(Reject::InvalidTarget));
            assert_eq!(
                g.issue(seat, Command::Act(Action::Recall)),
                Err(Reject::InvalidTarget)
            );
        }
    }

    #[test]
    fn dead_champion_rejects_orders() {
        let mut g = sandbox();
        let id = g.champion_id(Seat(0));
        g.apply_damage(id, 10_000.0, DamageType::True, None);
        g.tick();
        let cmd = Command::Order(StandingOrder::MoveTo(open_point(0)));
        assert_eq!(g.issue(Seat(0), cmd), Err(Reject::Dead));
    }

    #[test]
    fn reissuing_current_order_keeps_windup() {
        let mut g = sandbox();
        let p = open_point(0);
        place(&mut g, Seat(0), p);
        let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 1000.0);
        g.issue(Seat(0), attack(d)).unwrap();
        let def = g.balance().champion(ChampionKind::Gravel);
        let (windup, ad) = (secs(def.windup_frac / def.base.attack_speed), def.base.ad);
        g.advance(windup / 2);
        g.issue(Seat(0), attack(d)).unwrap();
        g.advance(windup - windup / 2);
        assert_eq!(g.unit(d).unwrap().hp, 1000.0 - ad);
    }
}
