//! Leveling and shopping: a bot spends its skill points by its champion's default
//! order and buys its build in the fountain or while dead.

use super::Ctx;
use crate::champions::{ChampionKind, default_level_order};
use crate::items::{ItemId, ItemSlot, Purchase, SLOTS};
use crate::orders::{Action, Command, Reject};
use crate::types::Slot;

/// Health Potions bought while the build is young.
const POTIONS: u8 = 2;

/// Each build includes early components and the equipment that replaces them. One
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
            AshPike,
            Ironroot,
        ],
        ChampionKind::Thorn => &[
            VitalityGem,
            Warcleaver,
            Boots,
            PaddedVest,
            BastionPlate,
            Stormbow,
            BloodBanner,
            TempestEdge,
        ],
        ChampionKind::Vesper => &[
            VitalityGem,
            ArchmageStaff,
            Boots,
            WovenCloak,
            NullMantle,
            FocusOrb,
            FrostLens,
            NightBloom,
        ],
        ChampionKind::Quill => &[
            VitalityGem,
            Stormbow,
            Boots,
            PaddedVest,
            NullMantle,
            Warcleaver,
            TempestEdge,
            AshPike,
        ],
        ChampionKind::Mender => &[
            VitalityGem,
            SpiritCharm,
            Boots,
            WovenCloak,
            BastionPlate,
            FocusOrb,
            TideBeacon,
            NullMantle,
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

/// A finished upgrade also satisfies earlier component goals in the scripted build.
pub(super) fn completed(items: &[Option<ItemSlot>; SLOTS], goal: ItemId) -> bool {
    fn includes(item: ItemId, goal: ItemId) -> bool {
        item == goal || item.components().iter().any(|&part| includes(part, goal))
    }
    items.iter().flatten().any(|slot| includes(slot.id, goal))
}

/// The first uncompleted goal in this champion's build.
pub(super) fn next_item(kind: ChampionKind, items: &[Option<ItemSlot>; SLOTS]) -> Option<ItemId> {
    build(kind)
        .iter()
        .copied()
        .find(|&id| !completed(items, id))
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
        if completed(&items, id) {
            continue;
        }
        let mut purchase = Purchase::quote(cx.b, items, id);
        let mut planned = purchase.complete(cx.b, gold);
        if matches!(planned, Err(Reject::InventoryFull)) {
            let Some(slot) = items.iter().position(|s| s.is_some_and(|s| s.id == potion)) else {
                break;
            };
            let count = items[slot].map_or(0, |s| s.count);
            for _ in 0..count {
                cmds.push(Command::Act(Action::Sell(potion)));
            }
            gold += f32::from(count) * cx.b.item(potion).cost * cx.b.shop.sell_refund_frac;
            items[slot] = None;
            purchase = Purchase::quote(cx.b, items, id);
            planned = purchase.complete(cx.b, gold);
        }
        let Ok(next) = planned else {
            break;
        };
        items = next;
        gold -= purchase.cost;
        cmds.push(Command::Act(Action::Buy(id)));
    }
    let young = build(me.champion)
        .iter()
        .filter(|&&id| completed(&items, id))
        .count()
        <= 3;
    while young && holds(&items, potion) < POTIONS {
        let purchase = Purchase::quote(cx.b, items, potion);
        let Ok(next) = purchase.complete(cx.b, gold) else {
            break;
        };
        items = next;
        gold -= purchase.cost;
        cmds.push(Command::Act(Action::Buy(potion)));
    }
    gold
}
