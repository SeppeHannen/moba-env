use crate::stats::Stats;
use crate::types::Role;

/// The five champions; v1 is a mirror match with one champion per role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChampionKind {
    Gravel,
    Thorn,
    Vesper,
    Quill,
    Mender,
}

impl ChampionKind {
    pub const ALL: [ChampionKind; 5] = [
        ChampionKind::Gravel,
        ChampionKind::Thorn,
        ChampionKind::Vesper,
        ChampionKind::Quill,
        ChampionKind::Mender,
    ];

    pub fn for_role(role: Role) -> ChampionKind {
        match role {
            Role::Top => ChampionKind::Gravel,
            Role::Jungle => ChampionKind::Thorn,
            Role::Mid => ChampionKind::Vesper,
            Role::Bot => ChampionKind::Quill,
            Role::Support => ChampionKind::Mender,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// A champion's tunable definition, stored in `Balance::champions`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChampionDef {
    /// Level 1 stats.
    pub base: Stats,
    /// Added per level after the first.
    pub growth: Stats,
    /// Ranged basic attacks launch a homing projectile; melee ones land at the end of the windup.
    pub ranged: bool,
    pub projectile_speed: f32,
    /// Fraction of the attack period spent winding up.
    pub windup_frac: f32,
}

impl ChampionDef {
    /// Stats at `level`: base plus growth for every level after the first.
    pub fn stats_at(&self, level: u8) -> Stats {
        self.base + self.growth.scaled(f32::from(level.saturating_sub(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_by_role_and_index() {
        let kinds = Role::ALL.map(ChampionKind::for_role);
        assert_eq!(kinds, ChampionKind::ALL);
        for (i, k) in ChampionKind::ALL.iter().enumerate() {
            assert_eq!(k.index(), i);
        }
    }
}
