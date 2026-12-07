//! Commands on the wire. A standing order crosses as the same dict that commands it,
//! so an observation's `me.order` reads like the command that set it.

use super::{List, Named, Wire};
use moba_core::map::{CampId, MapData};
use moba_core::orders::StandingOrder;
use serde::Serialize;

/// Camp `id`'s name, as commands and the catalog give it: the landmark at the camp's
/// position (`"blue haste camp"`). The standard map has one at every camp; a camp
/// without one would be named `""`.
pub(crate) fn camp_name(map: &MapData, id: CampId) -> &str {
    let pos = map.camps.get(usize::from(id.0)).map(|c| c.pos);
    let landmark = map.landmarks.iter().find(|l| Some(l.pos) == pos);
    landmark.map_or("", |l| &l.name)
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum OrderW {
    Hold,
    MoveTo {
        point: List<f64, 2>,
    },
    AttackUnit {
        target: u32,
        cast: Vec<&'static str>,
    },
    AttackMove {
        point: List<f64, 2>,
    },
    Farm {
        lane: &'static str,
    },
    Push {
        lane: &'static str,
    },
    ClearCamp {
        camp: String,
    },
    TakeObjective {
        objective: &'static str,
    },
    Follow {
        ally: u8,
    },
    Retreat,
}

impl Wire for StandingOrder {
    type Out = OrderW;
    fn wire(&self, map: &MapData) -> OrderW {
        match self {
            StandingOrder::Hold => OrderW::Hold,
            StandingOrder::MoveTo(point) => OrderW::MoveTo {
                point: point.wire(map),
            },
            StandingOrder::AttackUnit { target, cast } => OrderW::AttackUnit {
                target: target.0,
                cast: cast.wire(map),
            },
            StandingOrder::AttackMove(point) => OrderW::AttackMove {
                point: point.wire(map),
            },
            StandingOrder::Farm(lane) => OrderW::Farm { lane: lane.name() },
            StandingOrder::Push(lane) => OrderW::Push { lane: lane.name() },
            StandingOrder::ClearCamp(camp) => OrderW::ClearCamp {
                camp: camp_name(map, *camp).to_owned(),
            },
            StandingOrder::TakeObjective(objective) => OrderW::TakeObjective {
                objective: objective.name(),
            },
            StandingOrder::Follow(ally) => OrderW::Follow { ally: ally.0 },
            StandingOrder::Retreat => OrderW::Retreat,
        }
    }
}
