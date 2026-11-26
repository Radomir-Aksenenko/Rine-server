//! The item stack value shared by the game state and the packet writers.

/// Item stack. Only the damage component is modelled (`minecraft:damage`);
/// everything else on an item is the prototype default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stack {
    pub item: u32,
    pub count: i32,
    /// `minecraft:damage`: wear taken so far (0 = undamaged).
    pub damage: u16,
}

impl Stack {
    pub const EMPTY: Stack = Stack { item: 0, count: 0, damage: 0 };
    pub fn new(item: u32, count: i32) -> Self {
        Self::damaged(item, count, 0)
    }
    pub fn damaged(item: u32, count: i32, damage: u16) -> Self {
        if item == 0 || count <= 0 {
            Self::EMPTY
        } else {
            Self { item, count, damage }
        }
    }
    /// Same item and damage, another count. Keeps the wear of this stack.
    pub fn with_count(&self, count: i32) -> Self {
        Self::damaged(self.item, count, self.damage)
    }
    pub fn is_empty(&self) -> bool {
        self.item == 0 || self.count <= 0
    }
    /// Whether two stacks may merge (same item, same wear).
    pub fn same_kind(&self, other: &Stack) -> bool {
        self.item == other.item && self.damage == other.damage
    }
}

impl Stack {
    /// `ItemStack.CODEC` encode: `{id, count, components}`. Only the damage
    /// component is modelled; it is written when the item has taken wear.
    pub fn to_nbt(&self) -> rine_protocol::nbt::Tag {
        use rine_protocol::nbt::Tag;
        let reg = rine_data::get().registries.reg("minecraft:item");
        let mut c = Tag::compound()
            .with("id", Tag::String(reg.name(self.item).unwrap_or("minecraft:air").to_string()))
            .with("count", Tag::Int(self.count));
        if self.damage > 0 {
            c.put("components", Tag::compound().with("minecraft:damage", Tag::Int(i32::from(self.damage))));
        }
        c
    }

    /// `ItemStack.CODEC` decode. `None` for an unknown id or an invalid count
    /// (`count` defaults to 1 and must be 1..=99).
    pub fn from_nbt(t: &rine_protocol::nbt::Tag) -> Option<Stack> {
        let reg = rine_data::get().registries.reg("minecraft:item");
        let item = reg.id(t.get_str("id")?)?;
        let count = t.get_int_or("count", 1);
        if !(1..=99).contains(&count) {
            return None;
        }
        let damage = t.get("components").map_or(0, |c| c.get_int_or("minecraft:damage", 0)).clamp(0, u16::MAX as i32) as u16;
        Some(Stack::damaged(item, count, damage))
    }
}
