/// Shop items. Task 11 fills the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemId {
    HealthPotion,
}

/// One inventory slot: an item and how many are stacked in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemSlot {
    pub id: ItemId,
    pub count: u8,
}
