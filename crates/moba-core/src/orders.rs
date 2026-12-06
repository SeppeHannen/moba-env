use crate::abilities::{self, Summoner};
use crate::game::Game;
use crate::items::{self, ItemId};
use crate::map::{CampId, Objective};
use crate::math::Vec2;
use crate::types::{Lane, Seat, Slot, UnitId};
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
    AttackUnit { target: UnitId, cast: Vec<Slot> },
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
    NoCharges,
    NotAvailable,
    InvalidPoint,
    NotImplemented,
}

impl Game {
    /// Validates a command for `seat`. Standing orders take effect on the next tick;
    /// re-issuing the current standing order changes nothing. A cast or summoner
    /// spell is paid for at once and resolves at the start of the next tick; a
    /// level-up applies at once.
    /// A seat outside `Seat::ALL` is rejected as `InvalidTarget`.
    pub fn issue(&mut self, seat: Seat, cmd: Command) -> Result<(), Reject> {
        if !Seat::ALL.contains(&seat) {
            return Err(Reject::InvalidTarget);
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
            Command::Act(Action::Buy(item)) => items::buy(self, seat, item),
            Command::Act(Action::Sell(item)) => items::sell(self, seat, item),
            Command::Act(Action::UsePotion) => items::use_potion(self, seat),
            Command::Act(Action::PlaceWard { pos, kind }) => {
                vision::place_ward(self, seat, pos, kind)
            }
            Command::Act(_) => Err(Reject::NotImplemented),
        }
    }

    /// Replacing the order cancels any attack windup and makes the controller plan a new
    /// path on the next tick, regardless of the automatic re-path throttle. An
    /// `AttackUnit` target must be one the seat's team sees (`NotVisible`, whether it
    /// is hidden, dead, removed or never existed), then a living unit of another team
    /// (`InvalidTarget`).
    fn set_order(&mut self, seat: Seat, order: StandingOrder) -> Result<(), Reject> {
        let me = self.champion(seat);
        if !me.alive {
            return Err(Reject::Dead);
        }
        match &order {
            StandingOrder::Hold => {}
            StandingOrder::MoveTo(p) => {
                if !(p.x.is_finite() && p.y.is_finite()) {
                    return Err(Reject::InvalidPoint);
                }
            }
            StandingOrder::AttackUnit { target, .. } => {
                let t = vision::visible_unit(self, seat.team(), *target)?;
                if !t.alive || t.team == me.team {
                    return Err(Reject::InvalidTarget);
                }
            }
            _ => return Err(Reject::NotImplemented),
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
        u.attack.cancel(now);
        u.path_goal = None;
        u.repath_at = now;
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
    fn later_commands_not_implemented_yet() {
        let mut g = sandbox();
        let cmds = [
            Command::Order(StandingOrder::Retreat),
            Command::Order(StandingOrder::Follow(Seat(1))),
            Command::Act(Action::Recall),
        ];
        for cmd in cmds {
            assert_eq!(g.issue(Seat(0), cmd), Err(Reject::NotImplemented));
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
