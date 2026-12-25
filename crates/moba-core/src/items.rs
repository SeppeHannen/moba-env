//! The item catalog and the shop rules (spec section 6.10): buying and selling in the
//! fountain or while dead, health potions, and item stats as persistent modifiers.

use crate::balance::Balance;
use crate::game::Game;
use crate::orders::Reject;
use crate::stats::{StatMods, effective_stats};
use crate::types::{Seat, secs};
use crate::unit::{ChampionState, Status, StatusKind, Unit};

/// Number of inventory slots.
pub const SLOTS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemId {
    IronBlade,
    ApprenticeTome,
    QuickDagger,
    PaddedVest,
    WovenCloak,
    VitalityGem,
    ManaCrystal,
    Boots,
    Warcleaver,
    Stormbow,
    ArchmageStaff,
    FocusOrb,
    BastionPlate,
    NullMantle,
    SpiritCharm,
    HealthPotion,
    SentryWard,
    ForgeHammer,
    GaleKnife,
    SunCodex,
    MoonChalice,
    StoneGuard,
    VeilHood,
    RainBell,
    WindString,
    GlassDial,
    RuneMail,
    AshPike,
    TempestEdge,
    DawnSplitter,
    FrostLens,
    NightBloom,
    SparkNeedle,
    Ironroot,
    TideBeacon,
    BloodBanner,
}

/// Every item the shop sells, in `ItemId::index()` order.
pub const SHOP: [ItemId; 36] = [
    ItemId::IronBlade,
    ItemId::ApprenticeTome,
    ItemId::QuickDagger,
    ItemId::PaddedVest,
    ItemId::WovenCloak,
    ItemId::VitalityGem,
    ItemId::ManaCrystal,
    ItemId::Boots,
    ItemId::Warcleaver,
    ItemId::Stormbow,
    ItemId::ArchmageStaff,
    ItemId::FocusOrb,
    ItemId::BastionPlate,
    ItemId::NullMantle,
    ItemId::SpiritCharm,
    ItemId::HealthPotion,
    ItemId::SentryWard,
    ItemId::ForgeHammer,
    ItemId::GaleKnife,
    ItemId::SunCodex,
    ItemId::MoonChalice,
    ItemId::StoneGuard,
    ItemId::VeilHood,
    ItemId::RainBell,
    ItemId::WindString,
    ItemId::GlassDial,
    ItemId::RuneMail,
    ItemId::AshPike,
    ItemId::TempestEdge,
    ItemId::DawnSplitter,
    ItemId::FrostLens,
    ItemId::NightBloom,
    ItemId::SparkNeedle,
    ItemId::Ironroot,
    ItemId::TideBeacon,
    ItemId::BloodBanner,
];

impl ItemId {
    /// Direct ingredients, including repeated copies. Every edge goes to a cheaper item.
    pub fn components(self) -> &'static [ItemId] {
        use ItemId::*;
        match self {
            Warcleaver => &[ForgeHammer, IronBlade],
            Stormbow => &[GaleKnife, WindString],
            ArchmageStaff => &[SunCodex, ApprenticeTome],
            FocusOrb => &[MoonChalice, GlassDial],
            BastionPlate => &[StoneGuard, PaddedVest],
            NullMantle => &[VeilHood, WovenCloak],
            SpiritCharm => &[RainBell, VitalityGem],
            ForgeHammer => &[IronBlade, IronBlade],
            GaleKnife => &[IronBlade, QuickDagger],
            SunCodex => &[ApprenticeTome, ApprenticeTome],
            MoonChalice => &[ApprenticeTome, ManaCrystal],
            StoneGuard => &[PaddedVest, VitalityGem],
            VeilHood => &[WovenCloak, VitalityGem],
            RainBell => &[VitalityGem],
            WindString => &[QuickDagger, QuickDagger],
            GlassDial => &[ManaCrystal],
            RuneMail => &[PaddedVest, WovenCloak],
            AshPike => &[ForgeHammer, StoneGuard],
            TempestEdge => &[ForgeHammer, GaleKnife],
            DawnSplitter => &[ForgeHammer, ForgeHammer],
            FrostLens => &[SunCodex, VeilHood],
            NightBloom => &[SunCodex, SunCodex],
            SparkNeedle => &[SunCodex, WindString],
            Ironroot => &[RuneMail, StoneGuard],
            TideBeacon => &[RainBell, MoonChalice],
            BloodBanner => &[GaleKnife, RainBell],
            _ => &[],
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

/// What the shop sells an item for and what owning it gives.
#[derive(Clone, Debug, PartialEq)]
pub struct ItemDef {
    pub name: &'static str,
    pub cost: f32,
    /// Applied while the item is held (per unit of a stack).
    pub mods: StatMods,
    pub max_stack: u8,
}

/// One inventory slot: an item and how many are stacked in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemSlot {
    pub id: ItemId,
    pub count: u8,
}

/// Modifiers `u`'s held items give. They persist through death and respawn.
pub(crate) fn item_mods(b: &Balance, u: &Unit) -> StatMods {
    let Some(c) = u.champion() else {
        return StatMods::default();
    };
    c.items
        .iter()
        .flatten()
        .fold(StatMods::default(), |acc, slot| {
            let m = b.item(slot.id).mods;
            (0..slot.count).fold(acc, |acc, _| acc + m)
        })
}

/// All modifiers that persist on `u` without a status: its items.
pub(crate) fn persistent_mods(b: &Balance, u: &Unit) -> StatMods {
    item_mods(b, u)
}

/// Whether `seat`'s champion may trade now: dead, or inside its own fountain.
pub fn can_trade(game: &Game, seat: Seat) -> bool {
    let me = game.champion(seat);
    !me.alive
        || me.pos.distance(game.map.fountains[seat.team().index()]) <= game.map.fountain_radius
}

/// Remaining cost and inventory after reserving the ingredients for one purchase.
pub(crate) struct Purchase {
    pub cost: f32,
    item: ItemId,
    slots: [Option<ItemSlot>; SLOTS],
}

impl Purchase {
    /// Prefer complete components before crediting their ingredients, once per copy.
    fn reserve(&mut self, balance: &Balance, item: ItemId) {
        for &component in item.components() {
            if let Some(slot) = self
                .slots
                .iter_mut()
                .find(|s| s.is_some_and(|s| s.id == component))
            {
                // All recipe components are non-stackable equipment.
                *slot = None;
                self.cost -= balance.item(component).cost;
            } else {
                self.reserve(balance, component);
            }
        }
    }

    /// Work on a copy so rejection never charges gold or consumes equipment.
    pub(crate) fn quote(balance: &Balance, slots: [Option<ItemSlot>; SLOTS], item: ItemId) -> Self {
        let mut purchase = Self {
            item,
            cost: balance.item(item).cost,
            slots,
        };
        purchase.reserve(balance, item);
        purchase
    }

    /// Check funds and space against the proposed inventory, without mutating the match.
    pub(crate) fn complete(
        &self,
        balance: &Balance,
        gold: f32,
    ) -> Result<[Option<ItemSlot>; SLOTS], Reject> {
        let item = self.item;
        let mut slots = self.slots;
        if item == ItemId::Boots && slots.iter().flatten().any(|s| s.id == item) {
            return Err(Reject::InvalidTarget);
        }
        if gold < self.cost {
            return Err(Reject::NotEnoughGold);
        }
        let limit = balance.item(item).max_stack;
        let room = slots
            .iter()
            .position(|s| s.is_some_and(|s| s.id == item && s.count < limit));
        let index = room
            .or_else(|| slots.iter().position(Option::is_none))
            .ok_or(Reject::InventoryFull)?;
        slots[index]
            .get_or_insert(ItemSlot { id: item, count: 0 })
            .count += 1;
        Ok(slots)
    }
}

/// Price shown to this player, even when away from the fountain.
pub fn price(game: &Game, seat: Seat, item: ItemId) -> f32 {
    Purchase::quote(game.balance(), game.champion_state(seat).items, item).cost
}

/// Combine ingredients and buy one item atomically, filling existing stacks first.
pub(crate) fn buy(game: &mut Game, seat: Seat, item: ItemId) -> Result<(), Reject> {
    if !can_trade(game, seat) {
        return Err(Reject::NotInShop);
    }
    let champion = game.champion_state(seat);
    let purchase = Purchase::quote(game.balance(), champion.items, item);
    let slots = purchase.complete(game.balance(), champion.gold)?;
    change_inventory(game, seat, |c| {
        c.gold -= purchase.cost;
        c.items = slots;
    });
    Ok(())
}

/// Sells one `item` for the refund fraction of its cost. Checks in order: `NotInShop`;
/// `NotOwned`. Sells from the last slot holding it.
pub(crate) fn sell(game: &mut Game, seat: Seat, item: ItemId) -> Result<(), Reject> {
    if !can_trade(game, seat) {
        return Err(Reject::NotInShop);
    }
    let refund = game.balance().item(item).cost * game.balance().shop.sell_refund_frac;
    let Some(index) = game
        .champion_state(seat)
        .items
        .iter()
        .rposition(|s| s.is_some_and(|s| s.id == item))
    else {
        return Err(Reject::NotOwned);
    };
    change_inventory(game, seat, |c| {
        c.gold += refund;
        let slot = c.items[index].as_mut().expect("slot found above");
        slot.count -= 1;
        if slot.count == 0 {
            c.items[index] = None;
        }
    });
    Ok(())
}

/// Uses one Health Potion: an independent heal over time that starts now. Checks in
/// order: `Dead`; `NotOwned`. Takes the potion from the first slot holding one.
pub(crate) fn use_potion(game: &mut Game, seat: Seat) -> Result<(), Reject> {
    if !game.champion(seat).alive {
        return Err(Reject::Dead);
    }
    let index = slot_of(game.champion_state(seat), ItemId::HealthPotion).ok_or(Reject::NotOwned)?;
    let shop = &game.balance().shop;
    let (per_sec, duration) = (shop.potion_heal / shop.potion_secs, shop.potion_secs);
    let expires_at = game.tick + secs(duration);
    let id = game.champion_id(seat);
    let u = game.unit_mut(id).expect("champions are never removed");
    u.statuses.push(Status {
        kind: StatusKind::HealOverTime { per_sec },
        expires_at,
        source: None,
    });
    take_one(u.champion_mut().expect("champion state"), index);
    Ok(())
}

/// The first slot holding `item`.
pub(crate) fn slot_of(c: &ChampionState, item: ItemId) -> Option<usize> {
    c.items.iter().position(|s| s.is_some_and(|s| s.id == item))
}

/// Uses up one item of the stack in slot `index`, emptying the slot after the last.
/// For consumables, which give no stats.
pub(crate) fn take_one(c: &mut ChampionState, index: usize) {
    let slot = c.items[index].as_mut().expect("an occupied slot");
    slot.count -= 1;
    if slot.count == 0 {
        c.items[index] = None;
    }
}

/// Applies `change` to the champion's state, then recomputes its effective stats.
/// Health and mana the change adds to the maximum are gained at once.
fn change_inventory(game: &mut Game, seat: Seat, change: impl FnOnce(&mut ChampionState)) {
    let id = game.champion_id(seat);
    let balance = std::sync::Arc::clone(&game.config.balance);
    let u = game.unit_mut(id).expect("champions are never removed");
    change(u.champion_mut().expect("champion state"));
    let old = u.stats;
    let mods = u.mods() + persistent_mods(&balance, u);
    u.stats = effective_stats(&balance.combat, &u.base, &mods, u.strongest_slow());
    u.hp = (u.hp + (u.stats.max_hp - old.max_hp).max(0.0)).min(u.stats.max_hp);
    u.mana = (u.mana + (u.stats.max_mana - old.max_mana).max(0.0)).min(u.stats.max_mana);
}

/// Per-tick effect of `HealOverTime` statuses on `u`: HP per second, summed.
pub(crate) fn heal_rate(u: &Unit) -> f32 {
    u.statuses.iter().fold(0.0, |acc, s| match s.kind {
        StatusKind::HealOverTime { per_sec } => acc + per_sec,
        _ => acc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::champions::ChampionKind;
    use crate::math::Vec2;
    use crate::orders::{Action, Command, StandingOrder};
    use crate::testkit::*;
    use crate::types::TICKS_PER_SEC;

    const S0: Seat = Seat(0);

    fn buy(g: &mut Game, item: ItemId) -> Result<(), Reject> {
        g.issue(S0, Command::Act(Action::Buy(item)))
    }

    fn sell(g: &mut Game, item: ItemId) -> Result<(), Reject> {
        g.issue(S0, Command::Act(Action::Sell(item)))
    }

    fn potion(g: &mut Game) -> Result<(), Reject> {
        g.issue(S0, Command::Act(Action::UsePotion))
    }

    fn at_shop() -> Game {
        let mut g = sandbox();
        let fountain = g.map.fountains[0];
        place(&mut g, S0, fountain);
        g
    }

    fn state(g: &Game) -> &crate::unit::ChampionState {
        g.champion_state(S0)
    }

    fn set_gold(g: &mut Game, gold: f32) {
        let id = g.champion_id(S0);
        g.unit_mut(id).unwrap().champion_mut().unwrap().gold = gold;
    }

    #[test]
    fn catalog_matches_the_shop_list() {
        let b = Balance::default();
        assert_eq!(b.items.len(), SHOP.len());
        for (i, id) in SHOP.into_iter().enumerate() {
            assert_eq!(id.index(), i);
        }
        assert_eq!(b.item(ItemId::IronBlade).cost, 400.0);
        assert_eq!(b.item(ItemId::IronBlade).mods.flat.ad, 12.0);
        assert_eq!(b.item(ItemId::Warcleaver).cost, 3000.0);
        assert_eq!(b.item(ItemId::FocusOrb).mods.flat.max_mana, 400.0);
        assert_eq!(b.item(ItemId::SpiritCharm).mods.flat.mana_regen, 3.0);
        assert_eq!(b.item(ItemId::QuickDagger).mods.attack_speed_pct, 0.15);
        assert_eq!(b.item(ItemId::Boots).mods.flat.move_speed, 45.0);
        assert_eq!(b.item(ItemId::HealthPotion).max_stack, 5);
        assert_eq!(b.item(ItemId::SentryWard).max_stack, 2);
        assert_eq!(b.item(ItemId::SentryWard).cost, 75.0);
    }

    #[test]
    fn recipe_edges_are_acyclic_and_equipment_credit_never_exceeds_price() {
        let balance = Balance::default();
        for item in SHOP {
            let mut total = 0.0;
            for &component in item.components() {
                let def = balance.item(component);
                assert_eq!(def.max_stack, 1);
                total += def.cost;
            }
            assert!(total < balance.item(item).cost);
        }
    }

    #[test]
    fn full_inventory_combines_nested_components_once_or_changes_nothing() {
        use ItemId::*;
        let mut game = at_shop();
        set_gold(&mut game, 10000.0);
        for id in [
            ForgeHammer,
            IronBlade,
            Boots,
            HealthPotion,
            ManaCrystal,
            WovenCloak,
        ] {
            buy(&mut game, id).unwrap();
        }
        let cost = price(&game, S0, DawnSplitter);
        assert_eq!(cost, 3200.0 - 1050.0 - 400.0);
        let before = state(&game).items;
        set_gold(&mut game, cost - 1.0);
        assert_eq!(buy(&mut game, DawnSplitter), Err(Reject::NotEnoughGold));
        assert_eq!(state(&game).items, before);
        assert_eq!(state(&game).gold, cost - 1.0);
        set_gold(&mut game, cost);
        buy(&mut game, DawnSplitter).unwrap();
        let after = state(&game).items;
        assert_eq!(state(&game).gold, 0.0);
        assert_eq!(after[0].unwrap().id, DawnSplitter);
        assert_eq!(after[1], None);
        assert_eq!(after[2..], before[2..]);
        assert_eq!(item_mods(game.balance(), game.champion(S0)).flat.ad, 65.0);
        sell(&mut game, DawnSplitter).unwrap();
        assert_close(
            state(&game).gold,
            3200.0 * game.balance().shop.sell_refund_frac,
        );
    }

    #[test]
    fn buy_in_fountain_only() {
        let mut g = sandbox();
        place(&mut g, S0, open_point(0));
        assert_eq!(buy(&mut g, ItemId::IronBlade), Err(Reject::NotInShop));
        assert_eq!(sell(&mut g, ItemId::IronBlade), Err(Reject::NotInShop));
        assert_eq!(state(&g).gold, 500.0);
        let fountain = g.map.fountains[0];
        let edge = fountain + Vec2::new(g.map.fountain_radius, 0.0);
        place(&mut g, S0, edge);
        assert_eq!(buy(&mut g, ItemId::IronBlade), Ok(()));
        assert_eq!(state(&g).gold, 100.0);
        assert_eq!(
            state(&g).items[0],
            Some(ItemSlot {
                id: ItemId::IronBlade,
                count: 1
            })
        );
        // The enemy fountain is not a shop.
        let enemy = g.map.fountains[1];
        place(&mut g, S0, enemy);
        assert_eq!(buy(&mut g, ItemId::PaddedVest), Err(Reject::NotInShop));
    }

    #[test]
    fn buy_while_dead_allowed() {
        let mut g = sandbox();
        place(&mut g, S0, open_point(0));
        let id = g.champion_id(S0);
        g.apply_damage(id, 10_000.0, crate::stats::DamageType::True, None);
        g.tick();
        assert!(!g.champion(S0).alive);
        let pos = g.champion(S0).pos;
        assert_eq!(buy(&mut g, ItemId::IronBlade), Ok(()));
        assert_eq!(state(&g).items[0].unwrap().id, ItemId::IronBlade);
        assert_eq!(sell(&mut g, ItemId::IronBlade), Ok(()));
        assert_eq!(g.champion(S0).pos, pos);
    }

    #[test]
    fn not_enough_gold() {
        let mut g = at_shop();
        assert_eq!(buy(&mut g, ItemId::Warcleaver), Err(Reject::NotEnoughGold));
        set_gold(&mut g, 399.0);
        assert_eq!(buy(&mut g, ItemId::IronBlade), Err(Reject::NotEnoughGold));
        assert_eq!(state(&g).gold, 399.0);
        assert!(state(&g).items.iter().all(Option::is_none));
        set_gold(&mut g, 400.0);
        assert_eq!(buy(&mut g, ItemId::IronBlade), Ok(()));
        assert_eq!(state(&g).gold, 0.0);
    }

    #[test]
    fn inventory_full() {
        let mut g = at_shop();
        set_gold(&mut g, 10_000.0);
        let fill = [
            ItemId::IronBlade,
            ItemId::ApprenticeTome,
            ItemId::QuickDagger,
            ItemId::PaddedVest,
            ItemId::WovenCloak,
            ItemId::VitalityGem,
        ];
        for item in fill {
            assert_eq!(buy(&mut g, item), Ok(()));
        }
        let gold = state(&g).gold;
        assert_eq!(buy(&mut g, ItemId::ManaCrystal), Err(Reject::InventoryFull));
        assert_eq!(
            buy(&mut g, ItemId::HealthPotion),
            Err(Reject::InventoryFull)
        );
        assert_eq!(state(&g).gold, gold);
        // Selling frees a slot.
        assert_eq!(sell(&mut g, ItemId::WovenCloak), Ok(()));
        assert_eq!(buy(&mut g, ItemId::ManaCrystal), Ok(()));
    }

    #[test]
    fn stacks_fill_before_new_slots() {
        let mut g = at_shop();
        set_gold(&mut g, 10_000.0);
        for item in [
            ItemId::IronBlade,
            ItemId::ApprenticeTome,
            ItemId::QuickDagger,
            ItemId::PaddedVest,
            ItemId::WovenCloak,
        ] {
            buy(&mut g, item).unwrap();
        }
        // One free slot: five potions fit in it, a sixth does not.
        for _ in 0..5 {
            assert_eq!(buy(&mut g, ItemId::HealthPotion), Ok(()));
        }
        assert_eq!(state(&g).items[5].unwrap().count, 5);
        assert_eq!(
            buy(&mut g, ItemId::HealthPotion),
            Err(Reject::InventoryFull)
        );
        // A stack with room takes a purchase even when every slot is taken.
        sell(&mut g, ItemId::HealthPotion).unwrap();
        assert_eq!(buy(&mut g, ItemId::HealthPotion), Ok(()));
        assert_eq!(state(&g).items[5].unwrap().count, 5);
    }

    #[test]
    fn full_stack_opens_a_new_slot() {
        let mut g = at_shop();
        set_gold(&mut g, 10_000.0);
        for _ in 0..6 {
            buy(&mut g, ItemId::HealthPotion).unwrap();
        }
        assert_eq!(state(&g).items[0].unwrap().count, 5);
        assert_eq!(state(&g).items[1].unwrap().count, 1);
        for _ in 0..3 {
            buy(&mut g, ItemId::SentryWard).unwrap();
        }
        assert_eq!(state(&g).items[2].unwrap().count, 2);
        assert_eq!(state(&g).items[3].unwrap().count, 1);
    }

    #[test]
    fn boots_only_once() {
        let mut g = at_shop();
        assert_eq!(buy(&mut g, ItemId::Boots), Ok(()));
        let gold = state(&g).gold;
        assert_eq!(buy(&mut g, ItemId::Boots), Err(Reject::InvalidTarget));
        assert_eq!(state(&g).gold, gold);
        assert_eq!(sell(&mut g, ItemId::Boots), Ok(()));
        assert_eq!(buy(&mut g, ItemId::Boots), Ok(()));
    }

    #[test]
    fn item_stats_apply_to_damage() {
        let mut g = at_shop();
        let p = open_point(0);
        place(&mut g, S0, p);
        let d = spawn_dummy(&mut g, None, p + Vec2::new(100.0, 0.0), 1000.0);
        let ad = g.balance().champion(ChampionKind::Gravel).base.ad;
        let attack = |g: &mut Game| {
            g.issue(
                S0,
                Command::Order(StandingOrder::AttackUnit {
                    target: d,
                    cast: vec![],
                }),
            )
            .unwrap();
            g.advance(TICKS_PER_SEC * 2);
            1000.0 - g.unit(d).unwrap().hp
        };
        // No items: the unmodified attack lands (once or more in two seconds).
        let base_hits = attack(&mut g) / ad;
        assert!(base_hits >= 1.0 && base_hits.fract() == 0.0);
        let fountain = g.map.fountains[0];
        place(&mut g, S0, fountain);
        buy(&mut g, ItemId::IronBlade).unwrap();
        place(&mut g, S0, p);
        g.unit_mut(d).unwrap().hp = 1000.0;
        g.tick();
        assert_eq!(g.champion(S0).stats.ad, ad + 12.0);
        let id = g.champion_id(S0);
        g.unit_mut(id).unwrap().attack = Default::default();
        g.issue(
            S0,
            Command::Order(StandingOrder::AttackUnit {
                target: d,
                cast: vec![],
            }),
        )
        .unwrap();
        let before = g.unit(d).unwrap().hp;
        for _ in 0..TICKS_PER_SEC * 2 {
            g.tick();
            let hp = g.unit(d).unwrap().hp;
            if hp < before {
                assert_eq!(before - hp, ad + 12.0);
                return;
            }
        }
        panic!("the attack never landed");
    }

    #[test]
    fn sell_refunds_70pct() {
        let mut g = at_shop();
        buy(&mut g, ItemId::IronBlade).unwrap();
        assert_eq!(state(&g).gold, 100.0);
        assert_eq!(sell(&mut g, ItemId::IronBlade), Ok(()));
        assert_close(state(&g).gold, 100.0 + 0.7 * 400.0);
        assert!(state(&g).items.iter().all(Option::is_none));
        assert_eq!(sell(&mut g, ItemId::IronBlade), Err(Reject::NotOwned));
        // One unit of a stack at a time.
        buy(&mut g, ItemId::HealthPotion).unwrap();
        buy(&mut g, ItemId::HealthPotion).unwrap();
        let gold = state(&g).gold;
        sell(&mut g, ItemId::HealthPotion).unwrap();
        assert_close(state(&g).gold, gold + 35.0);
        assert_eq!(state(&g).items[0].unwrap().count, 1);
    }

    fn zero_regen(g: &mut Game) {
        let id = g.champion_id(S0);
        let u = g.unit_mut(id).unwrap();
        u.base.hp_regen = 0.0;
        u.stats.hp_regen = 0.0;
    }

    fn wound(g: &mut Game) -> UnitId {
        place(g, S0, open_point(0));
        zero_regen(g);
        let id = g.champion_id(S0);
        g.unit_mut(id).unwrap().hp = 100.0;
        id
    }

    use crate::types::UnitId;

    #[test]
    fn potion_heals_120_over_15s_and_stacks_to_5() {
        let mut g = at_shop();
        set_gold(&mut g, 10_000.0);
        for _ in 0..5 {
            buy(&mut g, ItemId::HealthPotion).unwrap();
        }
        assert_eq!(
            buy(&mut g, ItemId::HealthPotion),
            Ok(()),
            "a sixth takes a new slot"
        );
        assert_eq!(state(&g).items[0].unwrap().count, 5);
        let id = wound(&mut g);
        assert_eq!(potion(&mut g), Ok(()));
        assert_eq!(state(&g).items[0].unwrap().count, 4);
        g.advance(TICKS_PER_SEC * 15 / 2);
        assert_close(g.unit(id).unwrap().hp, 100.0 + 60.0);
        g.advance(TICKS_PER_SEC * 15 / 2 + 5);
        assert_close(g.unit(id).unwrap().hp, 220.0);
        assert!(g.unit(id).unwrap().statuses.is_empty());
    }

    #[test]
    fn potions_used_back_to_back_both_heal() {
        let mut g = at_shop();
        buy(&mut g, ItemId::HealthPotion).unwrap();
        buy(&mut g, ItemId::HealthPotion).unwrap();
        let id = wound(&mut g);
        potion(&mut g).unwrap();
        potion(&mut g).unwrap();
        assert!(state(&g).items.iter().all(Option::is_none));
        g.advance(TICKS_PER_SEC * 16);
        assert_close(g.unit(id).unwrap().hp, 100.0 + 240.0);
    }

    #[test]
    fn potion_rejects_when_none_owned_or_dead() {
        let mut g = sandbox();
        assert_eq!(potion(&mut g), Err(Reject::NotOwned));
        let mut g = at_shop();
        buy(&mut g, ItemId::HealthPotion).unwrap();
        let id = g.champion_id(S0);
        g.apply_damage(id, 10_000.0, crate::stats::DamageType::True, None);
        g.tick();
        assert_eq!(potion(&mut g), Err(Reject::Dead));
        assert_eq!(state(&g).items[0].unwrap().count, 1);
    }

    #[test]
    fn item_stats_persist_through_death_and_respawn() {
        let mut g = at_shop();
        set_gold(&mut g, 10_000.0);
        let base = g.champion(S0).stats;
        let plate = g.balance().item(ItemId::BastionPlate).mods.flat;
        let boots = g.balance().item(ItemId::Boots).mods.flat;
        buy(&mut g, ItemId::BastionPlate).unwrap();
        buy(&mut g, ItemId::Boots).unwrap();
        let s = g.champion(S0).stats;
        assert_eq!(s.max_hp, base.max_hp + plate.max_hp);
        assert_eq!(s.armor, base.armor + plate.armor);
        assert_eq!(s.move_speed, base.move_speed + boots.move_speed);
        assert_eq!(
            g.champion(S0).hp,
            base.max_hp + plate.max_hp,
            "added health is gained at once"
        );
        let id = g.champion_id(S0);
        g.apply_damage(id, 10_000.0, crate::stats::DamageType::True, None);
        g.tick();
        assert!(!g.champion(S0).alive);
        let respawn = state(&g).respawn_at.unwrap();
        g.advance(respawn - g.tick + 1);
        let u = g.champion(S0);
        assert!(u.alive);
        assert_eq!(u.stats.max_hp, base.max_hp + plate.max_hp);
        assert_eq!(u.stats.armor, base.armor + plate.armor);
        assert_eq!(u.stats.move_speed, base.move_speed + boots.move_speed);
        assert_eq!(u.hp, u.stats.max_hp);
        g.advance(5);
        assert_eq!(g.champion(S0).stats.armor, base.armor + plate.armor);
    }

    #[test]
    fn selling_removes_stats() {
        let mut g = at_shop();
        let base = g.champion(S0).stats;
        let gem = g.balance().item(ItemId::VitalityGem).mods.flat.max_hp;
        buy(&mut g, ItemId::VitalityGem).unwrap();
        assert_eq!(g.champion(S0).stats.max_hp, base.max_hp + gem);
        sell(&mut g, ItemId::VitalityGem).unwrap();
        assert_eq!(g.champion(S0).stats.max_hp, base.max_hp);
        assert!(g.champion(S0).hp <= base.max_hp);
    }

    /// Buying a max-HP item adds its HP to current health as well, hurt or not;
    /// selling it lowers the maximum and caps health at it, but takes nothing from a
    /// champion already below the new maximum.
    #[test]
    fn max_hp_items_add_health_on_buy_and_cap_it_on_sell() {
        let gem = sandbox()
            .balance()
            .item(ItemId::VitalityGem)
            .mods
            .flat
            .max_hp;
        for start in [1.0, 0.5] {
            let mut g = at_shop();
            let id = g.champion_id(S0);
            let base = g.champion(S0).stats.max_hp;
            g.unit_mut(id).unwrap().hp = base * start;
            buy(&mut g, ItemId::VitalityGem).unwrap();
            let u = g.champion(S0);
            assert_eq!(u.stats.max_hp, base + gem);
            assert_eq!(u.hp, base * start + gem, "from {start} of max");
            sell(&mut g, ItemId::VitalityGem).unwrap();
            let u = g.champion(S0);
            assert_eq!(u.stats.max_hp, base);
            assert_eq!(u.hp, (base * start + gem).min(base), "from {start} of max");
        }
    }

    /// Leveling up with items keeps their bonuses on top of the new level's base
    /// stats, and keeps the champion's health fraction of the new maximum.
    #[test]
    fn level_up_keeps_item_stats_and_the_health_fraction() {
        let mut g = at_shop();
        set_gold(&mut g, 10_000.0);
        buy(&mut g, ItemId::BastionPlate).unwrap();
        let plate = g.balance().item(ItemId::BastionPlate).mods.flat;
        let id = g.champion_id(S0);
        let max = g.champion(S0).stats.max_hp;
        g.unit_mut(id).unwrap().hp = max / 2.0;
        reach_level(&mut g, S0, 2);
        let level2 = g.balance().champion(ChampionKind::Gravel).stats_at(2);
        let u = g.champion(S0);
        assert_eq!(u.stats.max_hp, level2.max_hp + plate.max_hp);
        assert_eq!(u.stats.armor, level2.armor + plate.armor);
        assert!(u.stats.max_hp > max);
        assert_close(u.hp, u.stats.max_hp / 2.0);
    }

    #[test]
    fn buying_is_independent_of_issue_order() {
        let run = |first: u8, second: u8| {
            let mut g = sandbox();
            for s in [Seat(first), Seat(second)] {
                let f = g.map.fountains[s.team().index()];
                place(&mut g, s, f);
                g.issue(s, Command::Act(Action::Buy(ItemId::IronBlade)))
                    .unwrap();
            }
            g.advance(10);
            g.state_hash()
        };
        assert_eq!(run(0, 5), run(5, 0));
    }

    #[test]
    fn invalid_seat_rejected_without_panic() {
        let mut g = sandbox();
        for action in [
            Action::Buy(ItemId::IronBlade),
            Action::Sell(ItemId::IronBlade),
            Action::UsePotion,
        ] {
            assert_eq!(
                g.issue(Seat(10), Command::Act(action)),
                Err(Reject::InvalidTarget)
            );
        }
    }
}
