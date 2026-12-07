//! Leveling and shopping: a bot spends its skill points by its champion's default
//! order and buys its build in the fountain or while dead.

use super::Ctx;
use crate::champions::{ChampionKind, default_level_order};
use crate::items::{ItemId, ItemSlot, SLOTS};
use crate::orders::{Action, Command};
use crate::types::Slot;

/// Health Potions bought while the build is young.
const POTIONS: u8 = 2;

/// Each champion's items, in the order bought; together they fill the inventory. One
/// cheap starter, then the first big item, so it lands in the spec's 9 to 13 minutes.
pub(super) fn build(kind: ChampionKind) -> &'static [ItemId] {
    use ItemId::*;
    match kind {
        ChampionKind::Gravel => &[
            VitalityGem,
            Warcleaver,
            Boots,
            PaddedVest,
            BastionPlate,
            NullMantle,
        ],
        ChampionKind::Thorn => &[
            VitalityGem,
            Warcleaver,
            Boots,
            PaddedVest,
            BastionPlate,
            Stormbow,
        ],
        ChampionKind::Vesper => &[
            VitalityGem,
            ArchmageStaff,
            Boots,
            WovenCloak,
            NullMantle,
            FocusOrb,
        ],
        ChampionKind::Quill => &[
            VitalityGem,
            Stormbow,
            Boots,
            PaddedVest,
            NullMantle,
            Warcleaver,
        ],
        ChampionKind::Mender => &[
            VitalityGem,
            SpiritCharm,
            Boots,
            WovenCloak,
            BastionPlate,
            FocusOrb,
        ],
    }
}

pub(super) fn holds(items: &[Option<ItemSlot>; SLOTS], id: ItemId) -> u8 {
    items
        .iter()
        .flatten()
        .filter(|s| s.id == id)
        .map(|s| s.count)
        .sum()
}

/// The first item of the champion's build it does not hold.
pub(super) fn next_item(kind: ChampionKind, items: &[Option<ItemSlot>; SLOTS]) -> Option<ItemId> {
    build(kind)
        .iter()
        .copied()
        .find(|&id| holds(items, id) == 0)
}

/// Spends every skill point, each on the first ability of the default order whose
/// point is still unspent (or, off that order, on any ability that can rank up).
pub(super) fn level_up(cx: &Ctx) -> Vec<Command> {
    let me = &cx.obs.me;
    let order = default_level_order(me.champion);
    let mut ranks = me.ranks;
    let mut cmds = Vec::new();
    for _ in 0..me.skill_points {
        let can =
            |ranks: &[u8; 4], s: Slot| ranks[s.index()] < crate::abilities::max_rank(s, me.level);
        let mut seen = [0u8; 4];
        let next = order.iter().copied().find(|&s| {
            seen[s.index()] += 1;
            ranks[s.index()] < seen[s.index()] && can(&ranks, s)
        });
        let any = [Slot::Q, Slot::W, Slot::E, Slot::R];
        let Some(slot) = next.or_else(|| any.into_iter().find(|&s| can(&ranks, s))) else {
            break;
        };
        ranks[slot.index()] += 1;
        cmds.push(Command::Act(Action::LevelUp(slot)));
    }
    cmds
}

/// In the fountain or while dead: buys the build's next items in order while gold
/// lasts (selling Health Potions for room when the inventory is full), then, while
/// the build is young, tops potions up to `POTIONS`. Returns the gold left.
pub(super) fn shop(cx: &Ctx, cmds: &mut Vec<Command>) -> f32 {
    let me = &cx.obs.me;
    let mut gold = me.gold;
    if me.respawn_secs.is_none() && !cx.in_fountain() {
        return gold;
    }
    let mut items = me.items;
    let potion = ItemId::HealthPotion;
    for &id in build(me.champion) {
        if holds(&items, id) > 0 {
            continue;
        }
        let cost = cx.b.item(id).cost;
        if gold < cost {
            break;
        }
        if !items.iter().any(Option::is_none) {
            let Some(slot) = items.iter().position(|s| s.is_some_and(|s| s.id == potion)) else {
                break;
            };
            let count = items[slot].map_or(0, |s| s.count);
            for _ in 0..count {
                cmds.push(Command::Act(Action::Sell(potion)));
            }
            gold += f32::from(count) * cx.b.item(potion).cost * cx.b.shop.sell_refund_frac;
            items[slot] = None;
        }
        let slot = items
            .iter()
            .position(Option::is_none)
            .expect("a slot was freed");
        items[slot] = Some(ItemSlot { id, count: 1 });
        gold -= cost;
        cmds.push(Command::Act(Action::Buy(id)));
    }
    let young = build(me.champion)
        .iter()
        .filter(|&&id| holds(&items, id) > 0)
        .count()
        <= 3;
    let def = cx.b.item(potion);
    while young && holds(&items, potion) < POTIONS && gold >= def.cost {
        let stack = items
            .iter()
            .position(|s| s.is_some_and(|s| s.id == potion && s.count < def.max_stack));
        let Some(slot) = stack.or_else(|| items.iter().position(Option::is_none)) else {
            break;
        };
        let count = items[slot].map_or(0, |s| s.count) + 1;
        items[slot] = Some(ItemSlot { id: potion, count });
        gold -= def.cost;
        cmds.push(Command::Act(Action::Buy(potion)));
    }
    gold
}
