pub mod grid;
pub mod path;
mod standard;

pub use grid::{BushId, NavGrid};
pub use path::find_path;
pub use standard::camp_name;

use crate::math::Vec2;
use crate::types::{Lane, Team};
use std::sync::{Arc, OnceLock};

/// The version of the standard map, for replay headers: bumped whenever its geometry
/// (walls, bushes, lanes), landmarks, or camps change, so a replay names the map it
/// was played on.
pub const MAP_VERSION: u32 = 1;

pub const MAP_SIZE: f32 = 12000.0;
pub const CELL: f32 = 50.0;
pub const GRID_W: usize = 240;

/// Reflects a point across the map's anti-diagonal (Blue to Red).
pub fn mirror(p: Vec2) -> Vec2 {
    Vec2::new(MAP_SIZE - p.y, MAP_SIZE - p.x)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TowerTier {
    Outer,
    Inner,
    Base,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StructureKind {
    Tower {
        lane: Lane,
        tier: TowerTier,
    },
    /// `index` is 1 or 2, matching the landmark name `"<team> core tower <index>"`.
    CoreTower {
        index: u8,
    },
    Barracks {
        lane: Lane,
    },
    Core,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructureSpec {
    pub team: Team,
    pub kind: StructureKind,
    pub pos: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CampKind {
    Haste,
    Fury,
    Bats,
    Golem,
    Boars,
    Lizards,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CampId(pub u8);

#[derive(Clone, Debug, PartialEq)]
pub struct CampSpec {
    pub id: CampId,
    /// The team whose jungle the camp is in.
    pub side: Team,
    pub kind: CampKind,
    pub pos: Vec2,
    /// One entry per monster, relative to `pos`.
    pub monster_offsets: Vec<Vec2>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Objective {
    Ember,
    Titan,
}

/// Other names `MapData::landmark` answers to, each with the landmark it stands for:
/// mid lane is named at the map center, where it crosses the river.
pub const LANDMARK_ALIASES: [(&str, &str); 1] = [("mid lane", "map center")];

/// A named point; language-model observations and orders use these names.
#[derive(Clone, Debug, PartialEq)]
pub struct Landmark {
    pub name: String,
    pub pos: Vec2,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BushSpec {
    pub id: BushId,
    pub polygon: Vec<Vec2>,
}

/// Static map content: terrain, lanes, structure and camp placements, landmarks.
#[derive(Clone, Debug)]
pub struct MapData {
    pub grid: NavGrid,
    /// Wall polygons as rasterized into `grid`.
    pub walls: Vec<Vec<Vec2>>,
    pub bushes: Vec<BushSpec>,
    /// `lanes[team][lane]` runs from that team's base to the enemy base.
    pub lanes: [[Vec<Vec2>; 3]; 2],
    pub fountains: [Vec2; 2],
    pub fountain_radius: f32,
    pub structures: Vec<StructureSpec>,
    pub camps: Vec<CampSpec>,
    /// Indexed by `Objective as usize`.
    pub pits: [Vec2; 2],
    pub landmarks: Vec<Landmark>,
}

impl MapData {
    /// The standard map, built once and shared.
    pub fn standard() -> Arc<MapData> {
        static MAP: OnceLock<Arc<MapData>> = OnceLock::new();
        MAP.get_or_init(|| Arc::new(standard::build())).clone()
    }

    /// The landmark named `name`, or the one an alias in `LANDMARK_ALIASES` stands for.
    pub fn landmark(&self, name: &str) -> Option<&Landmark> {
        let name = LANDMARK_ALIASES
            .iter()
            .find(|&&(alias, _)| alias == name)
            .map_or(name, |&(_, target)| target);
        self.landmarks.iter().find(|l| l.name == name)
    }

    /// The landmark closest to `p`; the earliest in `landmarks` wins ties. `None`
    /// only for a map without landmarks.
    pub fn nearest_landmark(&self, p: Vec2) -> Option<&Landmark> {
        self.landmarks
            .iter()
            .min_by(|a, b| a.pos.distance_sq(p).total_cmp(&b.pos.distance_sq(p)))
    }

    pub fn pit(&self, o: Objective) -> Vec2 {
        self.pits[o as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::grid::cell_center;
    use super::*;
    use crate::hash::StateHasher;
    use crate::state_hash::Fingerprint;

    /// `MAP_VERSION` and the hash of the standard map's content at that version.
    const MAP_PIN: (u32, u64) = (1, 0x327f_f9b5_5a99_067c);

    /// A change to the standard map changes its content hash, which fails here until
    /// `MAP_VERSION` is bumped and `MAP_PIN` updated with it, so a replay's map version
    /// always names the map it was played on.
    #[test]
    fn map_version_pins_the_map_content() {
        let hash = content_hash(&MapData::standard());
        assert_eq!(
            (MAP_VERSION, hash),
            MAP_PIN,
            "the standard map's content hashes to {hash:#018x}: if the map changed, bump \
             MAP_VERSION and set MAP_PIN to (MAP_VERSION, {hash:#018x})"
        );
    }

    /// The state hash's hasher over the map's constants, every field of `map` (the grid
    /// cell by cell, its wall and then its bush), and the landmark aliases. `map` is
    /// unpacked field by field, so a field added later fails to compile here until it
    /// is hashed.
    fn content_hash(map: &MapData) -> u64 {
        let MapData {
            grid,
            walls,
            bushes,
            lanes,
            fountains,
            fountain_radius,
            structures,
            camps,
            pits,
            landmarks,
        } = map;
        let h = &mut StateHasher::new();
        MAP_SIZE.fingerprint(h);
        CELL.fingerprint(h);
        GRID_W.fingerprint(h);
        for iy in 0..GRID_W {
            for ix in 0..GRID_W {
                h.bool(grid.cell_open(ix, iy));
                grid.bush_at(cell_center(ix, iy)).fingerprint(h);
            }
        }
        walls.fingerprint(h);
        bushes.len().fingerprint(h);
        for BushSpec { id, polygon } in bushes {
            id.fingerprint(h);
            polygon.fingerprint(h);
        }
        lanes.fingerprint(h);
        fountains.fingerprint(h);
        fountain_radius.fingerprint(h);
        structures.len().fingerprint(h);
        for StructureSpec { team, kind, pos } in structures {
            team.fingerprint(h);
            kind.fingerprint(h);
            pos.fingerprint(h);
        }
        camps.len().fingerprint(h);
        for CampSpec {
            id,
            side,
            kind,
            pos,
            monster_offsets,
        } in camps
        {
            id.fingerprint(h);
            side.fingerprint(h);
            h.u32(*kind as u32);
            pos.fingerprint(h);
            monster_offsets.fingerprint(h);
        }
        pits.fingerprint(h);
        landmarks.len().fingerprint(h);
        for Landmark { name, pos } in landmarks {
            name.as_str().fingerprint(h);
            pos.fingerprint(h);
        }
        LANDMARK_ALIASES.len().fingerprint(h);
        for (alias, landmark) in LANDMARK_ALIASES {
            alias.fingerprint(h);
            landmark.fingerprint(h);
        }
        h.finish()
    }

    #[test]
    fn mirror_is_involution() {
        let p = Vec2::new(1234.0, 567.0);
        assert_eq!(mirror(mirror(p)), p);
    }
    /// Every lane resolves by its plain name; "mid lane" is an alias of "map center",
    /// which is where mid is named, not a point of its own.
    #[test]
    fn every_lane_resolves_by_name() {
        let m = MapData::standard();
        for lane in ["top lane", "mid lane", "bot lane"] {
            assert!(m.landmark(lane).is_some(), "{lane}");
        }
        assert_eq!(m.landmark("mid lane"), m.landmark("map center"));
        assert!(m.landmarks.iter().all(|l| l.name != "mid lane"));
    }

    #[test]
    fn nearest_landmark_without_landmarks_is_none() {
        let mut m = (*MapData::standard()).clone();
        m.landmarks.clear();
        assert_eq!(m.nearest_landmark(Vec2::new(6000.0, 6000.0)), None);
    }
}
