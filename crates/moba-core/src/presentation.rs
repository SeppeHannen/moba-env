//! Short-lived, team-filtered combat cues. No simulation decision reads this history.
//! Publication happens at the tick boundary even when nobody requests a frame.

use crate::abilities::Summoner;
use crate::champions::ChampionKind;
use crate::obs_id::TeamIds;
use crate::orders::CastTarget;
use crate::unit::{MinionKind, MonsterKind, UnitKind};
use crate::{Game, TICKS_PER_SEC, Team, Tick, UnitId, Vec2, vision};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug)]
pub enum Body {
    Hero(ChampionKind),
    Minion(MinionKind),
    Monster(MonsterKind),
    Ward,
    Building,
}

#[derive(Clone, Debug)]
pub struct Cue {
    pub tick: Tick,
    pub actor: UnitId,
    pub team: Option<Team>,
    pub from: Vec2,
    pub to: Option<Vec2>,
    pub action: &'static str,
    pub amount: f32,
    pub body: Body,
    pub counterpart: Option<UnitId>,
}

#[derive(Clone, Debug, Default)]
pub struct Motion {
    pub heading: Vec2,
    pub moving: bool,
    pub started: Option<Tick>,
    pub aim: Option<Vec2>,
    pub windup: f32,
    pub shield: f32,
    pub boosted: bool,
    pub resetting: bool,
    pub recalling: bool,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct History {
    pub(crate) cues: Vec<Cue>,
    pub(crate) motion: BTreeMap<UnitId, Motion>,
}

/// Snapshot just enough to distinguish a visible change from entering sight.
#[derive(Clone, Copy)]
pub(crate) struct Before {
    pos: Vec2,
    hp: f32,
    alive: bool,
    seen: [bool; 2],
    level: u8,
    gold: f32,
    shield: f32,
}

/// Capture the old values in unit order. New spawns append until cleanup.
pub(crate) fn before(game: &Game) -> Vec<Before> {
    game.units
        .iter()
        .map(|u| Before {
            pos: u.pos,
            hp: u.hp,
            alive: u.alive,
            seen: u.visible_to,
            level: u.champion().map_or(0, |c| c.level),
            gold: u.champion().map_or(0., |c| c.gold),
            shield: shield(u),
        })
        .collect()
}

/// Return the amount currently displayed on a shield bar.
fn shield(unit: &crate::unit::Unit) -> f32 {
    unit.statuses
        .iter()
        .map(|s| match s.kind {
            crate::unit::StatusKind::Shield(v) => v,
            _ => 0.,
        })
        .sum()
}

impl Game {
    /// Read only the effects observable by this team, using its public identities.
    pub fn recent_cues(&self, team: Team) -> &[Cue] {
        &self.history[team.index()].cues
    }

    /// Movement and target headings contain no position from before a reveal.
    pub fn motion(&self, team: Team) -> &BTreeMap<UnitId, Motion> {
        &self.history[team.index()].motion
    }

    /// Translate a currently visible unit to the same id as the public observation.
    pub fn visible_id(&self, team: Team, id: UnitId) -> Option<UnitId> {
        self.unit(id)
            .filter(|u| vision::sees_actor(self, team, u))
            .map(|_| TeamIds::new(self, team).view(id))
    }

    /// Remember a committed release. The other end must also be in view.
    pub(crate) fn signal(&mut self, actor: UnitId, target: CastTarget, action: &'static str) {
        if !self.config.player_controls {
            return;
        }
        for team in Team::ALL {
            let Some(u) = self
                .unit(actor)
                .filter(|u| vision::sees_actor(self, team, u))
            else {
                continue;
            };
            let to = match target {
                CastTarget::Unit(id) => self
                    .unit(id)
                    .filter(|v| vision::sees_actor(self, team, v))
                    .map(|v| v.pos),
                CastTarget::Point(p)
                    if u.team == Some(team) || vision::sees_point(self, team, p) =>
                {
                    Some(p)
                }
                _ => None,
            };
            let mut cue = Cue::new(self, team, u, action, to, 0.);
            if let CastTarget::Unit(id) = target {
                cue.counterpart = self.visible_id(team, id);
            }
            self.history[team.index()].cues.push(cue);
        }
    }

    /// Associate a summoner's resolution with its actual target.
    pub(crate) fn signal_summoner(&mut self, id: UnitId, target: CastTarget, spell: Summoner) {
        self.signal(
            id,
            target,
            match spell {
                Summoner::Flash => "Flash",
                Summoner::Heal => "Heal",
                Summoner::Smite => "Smite",
            },
        );
    }
}

impl Cue {
    /// Store the position at the moment of the action, never a live unit reference.
    fn new(
        game: &Game,
        team: Team,
        u: &crate::unit::Unit,
        action: &'static str,
        to: Option<Vec2>,
        amount: f32,
    ) -> Self {
        Self {
            tick: game.tick + 1,
            actor: TeamIds::new(game, team).view(u.id),
            counterpart: None,
            team: u.team,
            from: u.pos,
            to,
            action,
            amount,
            body: match &u.kind {
                UnitKind::Champion(c) => Body::Hero(c.champ),
                UnitKind::Monster(m) => Body::Monster(m.kind),
                UnitKind::Minion(m) => Body::Minion(m.kind),
                UnitKind::Ward(_) => Body::Ward,
                UnitKind::Structure(_) => Body::Building,
            },
        }
    }
}

/// Update once after vision, before dead units leave the engine.
pub(crate) fn publish(game: &mut Game, old: &[Before]) {
    for team in Team::ALL {
        let index = team.index();
        let mut history = std::mem::take(&mut game.history[index]);
        history
            .cues
            .retain(|c| game.tick + 1 - c.tick < TICKS_PER_SEC);
        let mut previous = std::mem::take(&mut history.motion);
        let ids = TeamIds::new(game, team);
        for (u, past) in game.units.iter().zip(old) {
            if !u.visible_to[index] && !game.seen_going[index].contains(&u.id) {
                continue;
            }
            if past.seen[index] {
                let mut note = |action, amount| {
                    history
                        .cues
                        .push(Cue::new(game, team, u, action, None, amount))
                };
                if past.alive && !u.alive {
                    note("death", 0.);
                }
                if !past.alive && u.alive {
                    note("spawn", 0.);
                }
                if past.hp > u.hp {
                    note("damage", past.hp - u.hp);
                }
                if u.hp > past.hp + 2. && past.alive {
                    note("heal", u.hp - past.hp);
                }
                if past.shield > 0. && shield(u) == 0. {
                    note("shield_end", past.shield - shield(u));
                }
                if let Some(c) = u.champion() {
                    if c.level > past.level {
                        note("level", f32::from(c.level));
                    }
                    if c.gold > past.gold + 1. && u.team == Some(team) {
                        note("gold", c.gold - past.gold);
                    }
                }
            }
            if !u.alive || !vision::sees_actor(game, team, u) {
                continue;
            }
            let key = ids.view(u.id);
            let mut motion = previous.remove(&key).unwrap_or_default();
            let delta = u.pos - past.pos;
            motion.moving = past.seen[index] && delta.length_sq() > 0.01;
            let target = match &u.kind {
                UnitKind::Structure(s) => s.last_target,
                _ => u.attack.windup_done_at.and(u.attack.target),
            };
            motion.aim = target
                .and_then(|id| game.unit(id))
                .filter(|v| v.visible_to[index] && v.alive)
                .map(|v| v.pos);
            if let Some(to) = motion.aim {
                motion.heading = (to - u.pos).normalized();
            } else if motion.moving {
                motion.heading = delta.normalized();
            }
            if let Some(end) = u.attack.windup_done_at {
                let start = *motion.started.get_or_insert(game.tick);
                motion.windup =
                    (game.tick + 1 - start) as f32 / end.saturating_sub(start).max(1) as f32;
            } else {
                motion.started = None;
                motion.windup = 0.;
            }
            motion.shield = shield(u);
            motion.boosted = matches!(u.kind, UnitKind::Minion(_))
                && crate::jungle::objective_mods(game, u, Some(team)).damage_dealt_pct > 0.;
            motion.resetting = matches!(&u.kind,UnitKind::Monster(m) if m.resetting);
            motion.recalling = u.champion().is_some_and(|c| c.recall_done_at.is_some());
            history.motion.insert(key, motion);
        }
        history.cues.sort_by_key(|cue| (cue.tick, cue.actor));
        game.history[index] = history;
    }
}
