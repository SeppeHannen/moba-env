pub mod vesper;

use crate::abilities::{AbilityDef, AbilityEffect};
use crate::game::Game;
use crate::stats::Stats;
use crate::types::Role;
use crate::unit::Unit;
use std::sync::Arc;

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
    /// Indexed by `Slot::index()`.
    pub abilities: [AbilityDef; 4],
}

impl ChampionDef {
    /// Stats at `level`: base plus growth for every level after the first.
    pub fn stats_at(&self, level: u8) -> Stats {
        self.base + self.growth.scaled(f32::from(level.saturating_sub(1)))
    }
}

/// Start of a tick: resolves the casts paid for since the last tick, in the order
/// they were issued, each from a caster that can still act. Resolving deals no
/// damage (see `effects`), so no cast stops another from resolving and issue order
/// favors no side.
pub(crate) fn resolve_casts(game: &mut Game) {
    let balance = Arc::clone(&game.config.balance);
    for cast in std::mem::take(&mut game.casts) {
        let Some(champ) = game
            .unit(cast.caster)
            .filter(|u| u.can_act())
            .and_then(Unit::champion)
            .map(|c| c.champ)
        else {
            continue;
        };
        let def = &balance.champion(champ).abilities[cast.slot.index()];
        match &def.effect {
            AbilityEffect::ArcBolt(p) => vesper::arc_bolt(game, &cast, def, p),
            AbilityEffect::GravityWell(p) => vesper::gravity_well(game, &cast, p),
            AbilityEffect::Blink => vesper::blink(game, &cast),
            AbilityEffect::Starfall(p) => vesper::starfall(game, &cast, p),
            AbilityEffect::Unimplemented => {}
        }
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
