use crate::champions::ChampionKind;
use crate::effects::Dash;
use crate::items::ItemSlot;
use crate::map::{CampId, CampKind, Objective, StructureKind};
use crate::math::Vec2;
use crate::orders::{StandingOrder, WardKind};
use crate::stats::{StatMods, Stats};
use crate::types::{Lane, Seat, Team, Tick, UnitId};

/// Anything with a position and hit points: champions, minions, structures, monsters, wards.
#[derive(Clone, Debug)]
pub struct Unit {
    pub id: UnitId,
    /// `None` for neutral units (jungle monsters).
    pub team: Option<Team>,
    pub kind: UnitKind,
    pub pos: Vec2,
    pub radius: f32,
    pub hp: f32,
    pub mana: f32,
    /// Stats before modifiers (for champions: at the current level).
    pub base: Stats,
    /// Effective stats, recomputed every tick from `base` and `statuses`.
    pub stats: Stats,
    pub statuses: Vec<Status>,
    pub attack: AttackState,
    /// Remaining waypoints, nearest first.
    pub path: Vec<Vec2>,
    /// The destination `path` was planned for; `None` makes the controller plan a new path.
    pub path_goal: Option<Vec2>,
    /// Earliest tick at which a new path may be planned (path-finding is throttled per unit).
    pub repath_at: Tick,
    /// The dash under way, if any; a dashing unit cannot attack, cast, or follow its order.
    pub dash: Option<Dash>,
    pub alive: bool,
    /// Indexed by `Team::index()`.
    pub visible_to: [bool; 2],
}

#[derive(Clone, Debug)]
pub enum UnitKind {
    Champion(Box<ChampionState>),
    Minion(MinionState),
    Structure(StructureState),
    Monster(MonsterState),
    Ward(WardState),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChampionState {
    pub seat: Seat,
    pub champ: ChampionKind,
    pub level: u8,
    pub xp: f32,
    pub gold: f32,
    pub skill_points: u8,
    /// Ability ranks, indexed by `Slot::index()`.
    pub ranks: [u8; 4],
    /// Tick each ability is next ready, indexed by `Slot::index()`.
    pub ready_at: [Tick; 4],
    pub flash_ready_at: Tick,
    /// Tick the role summoner spell (Smite or Heal) is next ready.
    pub spell_ready_at: Tick,
    pub items: [Option<ItemSlot>; 6],
    /// Stealth ward charges left.
    pub ward_charges: u8,
    /// While below the maximum charges: the tick the next charge is back.
    pub ward_recharge_at: Tick,
    pub order: StandingOrder,
    /// While the order is `AttackUnit`: the last tick its target was in the team's
    /// vision, and where it stood then.
    pub attack_seen: Option<(Tick, Vec2)>,
    pub respawn_at: Option<Tick>,
    pub recall_done_at: Option<Tick>,
    /// Indexed by seat: the last tick an enemy champion in that seat damaged this
    /// champion. Like `damage_log`, it covers one life and is cleared on respawn, so
    /// while dead it still shows the hits of the death tick.
    pub last_damaged_by: [Option<Tick>; 10],
    /// Recent hits taken from enemy champions: (tick, attacker seat, damage after
    /// mitigation). Decides who gets the kill when several land in the same tick.
    pub damage_log: Vec<(Tick, Seat, f32)>,
    /// The last tick, and victim, at which this champion damaged an enemy champion.
    pub last_champion_damage: Option<(Tick, UnitId)>,
    pub log: ChampionLog,
}

impl ChampionState {
    /// A level 1 champion holding still; later tasks set starting gold, skill points and wards.
    pub fn new(seat: Seat) -> ChampionState {
        ChampionState {
            seat,
            champ: ChampionKind::for_role(seat.role()),
            level: 1,
            xp: 0.0,
            gold: 0.0,
            skill_points: 0,
            ranks: [0; 4],
            ready_at: [0; 4],
            flash_ready_at: 0,
            spell_ready_at: 0,
            items: [None; 6],
            ward_charges: 0,
            ward_recharge_at: 0,
            order: StandingOrder::Hold,
            attack_seen: None,
            respawn_at: None,
            recall_done_at: None,
            last_damaged_by: [None; 10],
            damage_log: Vec::new(),
            last_champion_damage: None,
            log: ChampionLog::default(),
        }
    }
}

/// Per-champion match statistics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChampionLog {
    pub kills: u16,
    pub deaths: u16,
    pub assists: u16,
    pub minion_kills: u16,
    pub monster_kills: u16,
    pub damage_to_champions: f32,
    pub gold_earned: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StructureState {
    pub kind: StructureKind,
    pub respawn_at: Option<Tick>,
    /// Consecutive tower shots on the same champion.
    pub ramp: u8,
    pub last_target: Option<UnitId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MinionKind {
    Melee,
    Caster,
    Siege,
    Super,
}

impl MinionKind {
    pub const ALL: [MinionKind; 4] = [
        MinionKind::Melee,
        MinionKind::Caster,
        MinionKind::Siege,
        MinionKind::Super,
    ];

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MinionState {
    pub kind: MinionKind,
    /// One-based wave number. Zero denotes a manually placed unit.
    pub wave: u32,
    /// Lateral distance from the center line, in the team's frame of reference.
    pub file_offset: f32,
    pub lane: Lane,
    /// Index into the team's lane waypoints of the next one to walk to.
    pub waypoint: usize,
    pub aggro_target: Option<UnitId>,
    /// Where the current chase began; reset whenever the minion takes a different target.
    pub leash_origin: Option<Vec2>,
    /// Set while a minion that gave up a chase walks back to the lane without
    /// acquiring targets: the tick it started returning.
    pub returning_since: Option<Tick>,
}

impl MinionState {
    /// A minion that has just reached the first waypoint of `lane`.
    pub fn new(kind: MinionKind, lane: Lane) -> MinionState {
        MinionState {
            kind,
            lane,
            wave: 0,
            file_offset: 0.,
            waypoint: 1,
            aggro_target: None,
            leash_origin: None,
            returning_since: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonsterKind {
    HasteGuardian,
    FuryGuardian,
    Bat,
    Golem,
    Boar,
    Lizard,
    Ember,
    Titan,
}

impl MonsterKind {
    pub fn index(self) -> usize {
        self as usize
    }

    /// The monster every member of a camp of `kind` is.
    pub fn for_camp(kind: CampKind) -> MonsterKind {
        match kind {
            CampKind::Haste => MonsterKind::HasteGuardian,
            CampKind::Fury => MonsterKind::FuryGuardian,
            CampKind::Bats => MonsterKind::Bat,
            CampKind::Golem => MonsterKind::Golem,
            CampKind::Boars => MonsterKind::Boar,
            CampKind::Lizards => MonsterKind::Lizard,
        }
    }

    pub fn for_objective(o: Objective) -> MonsterKind {
        match o {
            Objective::Ember => MonsterKind::Ember,
            Objective::Titan => MonsterKind::Titan,
        }
    }

    /// The epic objective this monster is, if any.
    pub fn objective(self) -> Option<Objective> {
        match self {
            MonsterKind::Ember => Some(Objective::Ember),
            MonsterKind::Titan => Some(Objective::Titan),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonsterState {
    pub kind: MonsterKind,
    /// `None` for the epic objectives.
    pub camp: Option<CampId>,
    /// Where it spawned; it leashes and resets relative to this point.
    pub home: Vec2,
    /// The champion it is fighting.
    pub leash_target: Option<UnitId>,
    /// Champions that damaged it (or a campmate) since its last pass without a target, in
    /// ascending id order: the ones it may turn on when it has no target.
    pub attackers: Vec<UnitId>,
    /// Walking home after a leash: invulnerable, unaffected by statuses, and restored
    /// to full HP on arrival.
    pub resetting: bool,
}

impl MonsterState {
    /// An idle monster standing at `home`.
    pub fn new(kind: MonsterKind, camp: Option<CampId>, home: Vec2) -> MonsterState {
        MonsterState {
            kind,
            camp,
            home,
            leash_target: None,
            attackers: Vec::new(),
            resetting: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WardState {
    pub kind: WardKind,
    /// The champion that placed it.
    pub owner: Seat,
    /// The ward is removed at the end of the tick before this one; `None` lasts until killed.
    pub expires_at: Option<Tick>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Status {
    pub kind: StatusKind,
    /// The status is removed at the start of this tick.
    pub expires_at: Tick,
    pub source: Option<UnitId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StatusKind {
    /// Move speed reduction as a fraction; only the strongest slow applies.
    Slow(f32),
    /// Cannot move.
    Root,
    /// Cannot move, attack, or cast.
    Stun,
    /// A disabling displacement whose height never changes the ground hitbox.
    Airborne {
        duration: Tick,
    },
    /// Remaining shield; absorbs damage before HP.
    Shield(f32),
    Mods(StatMods),
    /// True damage per second, dealt by the status's source.
    Burn {
        dps: f32,
    },
    Revealed,
    /// A Health Potion: this much HP per second until the status ends.
    HealOverTime {
        per_sec: f32,
    },
    /// Haste camp buff: these modifiers.
    HasteBuff(StatMods),
    /// Fury camp buff: basic attacks give their target a burn of `burn_dps` true damage
    /// per second and a `slow` (a fraction), both for `secs` seconds.
    FuryBuff {
        burn_dps: f32,
        slow: f32,
        secs: f32,
    },
    /// Titan blessing: these modifiers, recall time halved (see
    /// `jungle::recall_time_factor`), and allied minions nearby strengthened (see
    /// `jungle::objective_mods`).
    TitanBlessing(StatMods),
    /// The next basic attack deals `bonus` more physical damage and slows its target
    /// by `slow` (a fraction) for `slow_secs` seconds. Used up when that attack's
    /// windup finishes (see `combat::combat_phase`).
    EmpoweredAttack {
        bonus: f32,
        slow: f32,
        slow_secs: f32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AttackState {
    /// Current attack target; kept after an attack lands, cleared on cancel.
    pub target: Option<UnitId>,
    /// End of the current windup: the attack lands at the end of tick `windup_done_at - 1`.
    pub windup_done_at: Option<Tick>,
    /// Earliest tick the next attack may start.
    pub next_attack_at: Tick,
}

impl AttackState {
    /// Drops the target and any windup. A windup cancelled before it lands also
    /// resets the attack timer, so a new attack may start at `now`.
    pub fn cancel(&mut self, now: Tick) {
        if self.windup_done_at.take().is_some() {
            self.next_attack_at = now;
        }
        self.target = None;
    }
}

impl Unit {
    pub fn champion(&self) -> Option<&ChampionState> {
        match &self.kind {
            UnitKind::Champion(c) => Some(c),
            _ => None,
        }
    }

    pub fn champion_mut(&mut self) -> Option<&mut ChampionState> {
        match &mut self.kind {
            UnitKind::Champion(c) => Some(c),
            _ => None,
        }
    }

    pub fn monster(&self) -> Option<&MonsterState> {
        match &self.kind {
            UnitKind::Monster(m) => Some(m),
            _ => None,
        }
    }

    pub fn seat(&self) -> Option<Seat> {
        self.champion().map(|c| c.seat)
    }

    /// Alive with HP left. A unit at zero HP never moves or starts an attack, even
    /// before the death phase marks it dead. Windups land if their attacker could act
    /// when the combat phase began (see `combat::combat_phase`).
    pub fn can_act(&self) -> bool {
        self.alive && self.hp > 0.0
    }

    pub fn is_stunned(&self) -> bool {
        self.statuses.iter().any(|s| s.kind.disables_actions())
    }

    /// Rooted or stunned.
    pub fn is_immobile(&self) -> bool {
        self.statuses
            .iter()
            .any(|s| s.kind == StatusKind::Root || s.kind.disables_actions())
    }

    /// Sum of the modifiers of all `Mods`, `HasteBuff`, and `TitanBlessing` statuses.
    pub fn mods(&self) -> StatMods {
        self.statuses
            .iter()
            .fold(StatMods::default(), |acc, s| match s.kind {
                StatusKind::Mods(m) | StatusKind::HasteBuff(m) | StatusKind::TitanBlessing(m) => {
                    acc + m
                }
                _ => acc,
            })
    }

    pub fn strongest_slow(&self) -> f32 {
        self.statuses.iter().fold(0.0, |acc: f32, s| match s.kind {
            StatusKind::Slow(f) => acc.max(f),
            _ => acc,
        })
    }

    /// Champions, minions, and monsters: what abilities can target and hit.
    /// Structures and wards only take basic attacks.
    pub fn ability_targetable(&self) -> bool {
        matches!(
            self.kind,
            UnitKind::Champion(_) | UnitKind::Minion(_) | UnitKind::Monster(_)
        )
    }

    /// Edge-to-edge range check.
    pub fn in_range(&self, other: &Unit, range: f32) -> bool {
        self.pos.distance(other.pos) <= range + self.radius + other.radius
    }
}

impl StatusKind {
    /// Whether this effect blocks movement, attacks and casts.
    pub fn disables_actions(self) -> bool {
        matches!(self, Self::Stun | Self::Airborne { .. })
    }
}
