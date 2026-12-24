//! Geometry and transient cues that supplement a player observation.
use super::Named;
use moba_core::{
    Game, Lane, Seat, Team, Vec2, effects::Area, map::MapData, unit::StatusKind, vision,
};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct Terrain {
    walls: Vec<Vec<[f32; 2]>>,
    bushes: Vec<Vec<[f32; 2]>>,
    lanes: Vec<(&'static str, Vec<[f32; 2]>)>,
}

/// Convert map paths to planar vertex lists.
fn vertices(path: &[Vec2]) -> Vec<[f32; 2]> {
    path.iter().map(|p| [p.x, p.y]).collect()
}

/// Export authored geometry once per map.
pub(crate) fn terrain(map: &MapData) -> Terrain {
    Terrain {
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
pub(crate) struct Cues {
    effects: Vec<Effect>,
    airborne: Vec<(u8, f32)>,
    winding_up: Vec<u8>,
    dashing: Vec<u8>,
}
#[derive(Serialize)]
struct Effect {
    kind: &'static str,
    team: &'static str,
    pos: [f32; 2],
    radius: f32,
    outline: Vec<[f32; 2]>,
}

/// Include only effects whose ground anchor the team sees.
pub(crate) fn cues(game: &Game, seat: Seat) -> Cues {
    let team = seat.team();
    let mut effects = Vec::new();
    for p in &game.projectiles {
        if vision::sees_point(game, team, p.pos) {
            effects.push(Effect {
                kind: "projectile",
                team: p.team.name(),
                pos: [p.pos.x, p.pos.y],
                radius: 18.,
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
            effects.push(Effect {
                kind: "zone",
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
    Cues {
        effects,
        airborne,
        winding_up,
        dashing,
    }
}
