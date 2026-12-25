//! Geometry and transient cues that supplement a player observation.
use super::observation::StatusKindW;
use super::{Named, Wire, game_secs, num};
use moba_core::abilities::{
    AbilityDef, AmountKind, ScalingStat, SpellAmount, Summoner, rank_count,
};
use moba_core::kit_text::ability_summary;
use moba_core::stats::Stats;
use moba_core::{Game, Lane, Seat, Team, Vec2, effects::Area, unit::StatusKind, vision};
use moba_core::{Slot, items};
use moba_core::{abilities::AbilityEffect, combat::ProjectileKind, presentation::Body};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
pub(crate) struct Terrain {
    models: Vec<&'static str>,
    shapes: Vec<Shape>,
    walls: Vec<Vec<[f32; 2]>>,
    bushes: Vec<Vec<[f32; 2]>>,
    lanes: Vec<(&'static str, Vec<[f32; 2]>)>,
}

/// Convert map paths to planar vertex lists.
fn vertices(path: &[Vec2]) -> Vec<[f32; 2]> {
    path.iter().map(|p| [p.x, p.y]).collect()
}

/// Export authored geometry once per map.
pub(crate) fn terrain(game: &Game) -> Terrain {
    let map = &game.map;
    let shapes = game
        .balance()
        .champions
        .iter()
        .flat_map(|champion| &champion.abilities)
        .map(|a| {
            let (radius, width) = match &a.effect {
                AbilityEffect::Landslide(p) => {
                    (p.radius + game.balance().combat.champion_radius, 0.)
                }
                AbilityEffect::Bramble(p) => (p.radius + game.balance().combat.champion_radius, 0.),
                AbilityEffect::GravityWell(p) => (p.radius, 0.),
                AbilityEffect::Starfall(p) => (p.radius, 0.),
                AbilityEffect::Sanctuary(p) => (p.radius, 0.),
                AbilityEffect::ArcBolt(p) => (0., p.width),
                AbilityEffect::Volley(p) => (0., p.width),
                AbilityEffect::Longshot(p) => (0., p.width),
                AbilityEffect::Bind(p) => (0., p.width),
                _ => (0., 0.),
            };
            Shape {
                summary: ability_summary(&a.effect),
                cast_ticks: a.effect.cast_ticks(),
                name: a.name,
                radius,
                width,
            }
        })
        .collect();
    Terrain {
        models: [
            moba_core::unit::MinionKind::NAMES,
            moba_core::unit::MonsterKind::NAMES,
            moba_core::orders::WardKind::NAMES,
        ]
        .concat(),
        shapes,
        walls: map.walls.iter().map(|w| vertices(w)).collect(),
        bushes: map.bushes.iter().map(|b| vertices(&b.polygon)).collect(),
        lanes: Lane::ALL
            .iter()
            .map(|lane| {
                (
                    lane.name(),
                    vertices(&map.lanes[Team::Blue.index()][lane.index()]),
                )
            })
            .collect(),
    }
}

#[derive(Serialize)]
struct Shape {
    summary: String,
    cast_ticks: u32,
    name: &'static str,
    radius: f32,
    width: f32,
}

#[derive(Serialize)]
struct Cue {
    tick: u32,
    actor: u32,
    team: Option<&'static str>,
    from: [f32; 2],
    to: Option<[f32; 2]>,
    action: &'static str,
    amount: f32,
    body: &'static str,
    kind: &'static str,
    counterpart: Option<u32>,
}

#[derive(Serialize)]
struct CastBar {
    name: &'static str,
    duration: u32,
    remaining: u32,
}

#[derive(Serialize)]
struct Motion {
    casting: Option<CastBar>,
    actor: u32,
    heading: [f32; 2],
    moving: bool,
    aim: Option<[f32; 2]>,
    windup: f32,
    shield: f32,
    boosted: bool,
    resetting: bool,
    recalling: bool,
    statuses: Vec<StatusKindW>,
}

#[derive(Serialize)]
struct PersonalScore {
    kills: u16,
    deaths: u16,
    assists: u16,
    minion_kills: u16,
}

super::mirror!(SpellAmount => SpellAmountW {
    kind: AmountKind, base: f32, stat: ScalingStat, stat_value: f32, ratio: f32,
    total: f32, pulses: u32, missing_health_ratio: f32,
});

#[derive(Serialize)]
struct RankValues {
    mana: f64,
    duration: f64,
    amount: Option<SpellAmountW>,
    bonuses: BTreeMap<&'static str, f64>,
}

#[derive(Serialize)]
struct AbilityPreview {
    current: RankValues,
    next_rank: Option<RankValues>,
}

/// Include secondary effects that change on upgrade, such as armor and on-hit healing.
fn rank_values(game: &Game, ability: &AbilityDef, rank: u8, stats: &Stats) -> RankValues {
    let index = usize::from(rank - 1);
    let mut bonuses = BTreeMap::new();
    match &ability.effect {
        AbilityEffect::StoneSkin(p) => {
            bonuses.insert("armor", num(p.armor[index]));
        }
        AbilityEffect::Bramble(p) => {
            bonuses.insert("minion_heal", num(p.heal[index]));
            bonuses.insert(
                "champion_or_monster_heal",
                num(p.heal_champion_or_monster[index]),
            );
        }
        _ => {}
    }
    RankValues {
        mana: num(ability.mana[index]),
        duration: game_secs(ability.cooldown_ticks(index, stats.ability_haste)),
        amount: ability.effect.preview(rank, stats).wire(&game.map),
        bonuses,
    }
}

/// Compare ranks at identical caster stats without consulting any target.
fn ability_previews(game: &Game, seat: Seat) -> BTreeMap<&'static str, AbilityPreview> {
    let own = game.champion_state(seat);
    let stats = &game.champion(seat).stats;
    let kit = game.balance().champion(own.champ);
    let mut previews = BTreeMap::new();
    for slot in [Slot::Q, Slot::W, Slot::E, Slot::R] {
        let rank = own.ranks[slot.index()];
        let ability = &kit.abilities[slot.index()];
        let current = rank_values(game, ability, rank.max(1), stats);
        let next_rank = (rank > 0 && rank < rank_count(slot))
            .then(|| rank_values(game, ability, rank + 1, stats));
        previews.insert(slot.name(), AbilityPreview { current, next_rank });
    }
    previews
}

/// Return the level-scaled effect of the player's non-Flash summoner.
fn summoner_amount(game: &Game, seat: Seat) -> SpellAmountW {
    let own = game.champion_state(seat);
    let spell = Summoner::for_role(seat.role());
    let balance = &game.balance().summoners;
    let amount = match spell {
        Summoner::Smite => SpellAmount::smite(balance, own.level),
        Summoner::Heal => SpellAmount::heal(balance, own.level),
        Summoner::Flash => unreachable!("Flash is the fixed first summoner"),
    };
    amount.wire(&game.map)
}

#[derive(Serialize)]
pub(crate) struct Cues {
    abilities: BTreeMap<&'static str, AbilityPreview>,
    spell_amount: SpellAmountW,
    personal: PersonalScore,
    prices: Vec<(&'static str, f32)>,
    can_trade: bool,
    motion: Vec<Motion>,
    recent: Vec<Cue>,
    effects: Vec<Effect>,
    airborne: Vec<(u8, f32)>,
    winding_up: Vec<u8>,
    dashing: Vec<u8>,
}
#[derive(Serialize)]
struct Effect {
    spell: Option<&'static str>,
    direction: [f32; 2],
    owner: Option<u32>,
    target: Option<u32>,
    starts: u32,
    ends: u32,
    kind: &'static str,
    team: &'static str,
    pos: [f32; 2],
    radius: f32,
    outline: Vec<[f32; 2]>,
}

fn point(p: Vec2) -> [f32; 2] {
    [p.x, p.y]
}

/// Reveal spell art only while the caster is also visible to this team.
fn visible_source(
    game: &Game,
    team: Team,
    source: moba_core::UnitId,
    cast: Option<moba_core::abilities::CastOrigin>,
) -> (Option<u32>, Option<&'static str>) {
    let Some(owner) = game.visible_id(team, source) else {
        return (None, None);
    };
    let spell = cast.map(|cast| {
        let caster = game
            .unit(source)
            .and_then(|u| u.champion())
            .expect("only champions cast");
        game.balance().champion(caster.champ).abilities[cast.slot.index()].name
    });
    (Some(owner.0), spell)
}

/// Include only effects whose ground anchor the team sees.
pub(crate) fn cues(game: &Game, seat: Seat) -> Cues {
    let team = seat.team();
    let mut effects = Vec::new();
    for p in &game.projectiles {
        if vision::sees_point(game, team, p.pos) {
            let (direction, radius, target, cast) = match p.kind {
                ProjectileKind::Line {
                    dir, width, cast, ..
                } => (point(dir), width * 0.5, None, cast),
                ProjectileKind::Homing { target, .. } => {
                    let seen = game.visible_id(team, target);
                    let dir = seen
                        .and_then(|_| game.unit(target))
                        .map_or(Vec2::ZERO, |u| (u.pos - p.pos).normalized());
                    (point(dir), 18., seen.map(|id| id.0), None)
                }
            };
            let (owner, spell) = visible_source(game, team, p.owner, cast);
            effects.push(Effect {
                spell,
                direction,
                owner,
                target,
                starts: game.tick,
                ends: game.tick,
                kind: "projectile",
                team: p.team.name(),
                pos: [p.pos.x, p.pos.y],
                radius,
                outline: vec![],
            });
        }
    }
    for z in &game.zones {
        let (p, radius, outline) = match z.area {
            Area::Circle { center, radius } => (center, radius, vec![]),
            Area::Rect {
                from,
                dir,
                length,
                width,
            } => {
                let edge = Vec2::new(-dir.y, dir.x) * (width / 2.);
                let end = from + dir * length;
                (
                    from,
                    0.,
                    vertices(&[from - edge, from + edge, end + edge, end - edge]),
                )
            }
        };
        if vision::sees_point(game, team, p) {
            let (owner, spell) = visible_source(game, team, z.source, z.cast);
            effects.push(Effect {
                spell,
                kind: "zone",
                direction: [0., 0.],
                owner,
                target: None,
                starts: z.starts_at,
                ends: z.ends_at,
                team: z.team.name(),
                pos: [p.x, p.y],
                radius,
                outline,
            });
        }
    }
    let mut airborne = Vec::new();
    let mut winding_up = Vec::new();
    let mut dashing = Vec::new();
    for target in Seat::ALL {
        let unit = game.champion(target);
        if unit.visible_to[team.index()] {
            if unit.attack.windup_done_at.is_some() {
                winding_up.push(target.0);
            }
            if unit.dash.is_some() {
                dashing.push(target.0);
            }
            for status in &unit.statuses {
                if let StatusKind::Airborne { duration } = status.kind {
                    let remaining = status.expires_at.saturating_sub(game.tick);
                    if remaining > 0 {
                        airborne.push((target.0, 1. - remaining as f32 / duration as f32));
                    }
                }
            }
        }
    }
    let hero = game.visible_id(team, game.champion(seat).id);
    let recent = game
        .recent_cues(team)
        .iter()
        .filter(|cue| match cue.action {
            "gold" | "last_hit" | "cancel" | "lost_target" | "lost_shot" => Some(cue.actor) == hero,
            "dealt" | "blocked" => cue.counterpart == hero,
            _ => true,
        })
        .map(|cue| Cue {
            counterpart: cue.counterpart.map(|id| id.0),
            kind: match cue.body {
                Body::Hero(_) => "champion",
                Body::Minion(_) => "minion",
                Body::Monster(_) => "monster",
                Body::Ward => "ward",
                Body::Building => "building",
            },
            actor: cue.actor.0,
            team: cue.team.map(Named::name),
            tick: cue.tick,
            from: point(cue.from),
            to: cue.to.map(point),
            action: cue.action,
            amount: cue.amount,
            body: match cue.body {
                Body::Hero(c) => c.name(),
                Body::Minion(m) => m.name(),
                Body::Monster(m) => m.name(),
                Body::Ward => "ward",
                Body::Building => "building",
            },
        })
        .collect();
    let mut motion: Vec<_> = game
        .units
        .iter()
        .filter(|u| u.visible_to[team.index()] && u.alive)
        .filter_map(|u| {
            let actor = game.visible_id(team, u.id)?;
            let m = game.motion(team).get(&actor)?;
            let casting = game.casting(u.id).map(|(slot, release)| {
                let champion = u.champion().expect("only champions cast");
                let def = &game.balance().champion(champion.champ).abilities[slot.index()];
                CastBar {
                    name: def.name,
                    duration: def.effect.cast_ticks(),
                    remaining: release - game.tick,
                }
            });
            Some(Motion {
                casting,
                actor: actor.0,
                heading: point(m.heading),
                moving: m.moving,
                aim: m.aim.map(point),
                windup: m.windup,
                shield: m.shield,
                boosted: m.boosted,
                resetting: m.resetting,
                recalling: m.recalling,
                statuses: u.statuses.iter().map(|s| s.kind.wire(&game.map)).collect(),
            })
        })
        .collect();
    motion.sort_by_key(|m| m.actor);
    let own = &game.champion_state(seat).log;
    Cues {
        abilities: ability_previews(game, seat),
        spell_amount: summoner_amount(game, seat),
        personal: PersonalScore {
            kills: own.kills,
            deaths: own.deaths,
            assists: own.assists,
            minion_kills: own.minion_kills,
        },
        prices: items::SHOP
            .iter()
            .map(|&id| (id.name(), items::price(game, seat, id)))
            .collect(),
        can_trade: items::can_trade(game, seat),
        recent,
        motion,
        effects,
        airborne,
        winding_up,
        dashing,
    }
}
