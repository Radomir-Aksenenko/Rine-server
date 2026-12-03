//! Pure vanilla 26.3 item-drop kinematics, container stack splitting, fire-resistance
//! LUT, and container-item destruction helpers (`Containers`, `Block.popResource`,
//! `LivingEntity.createItemStackToDrop`, `ItemEntity`, `ItemUtils.onContainerDestroyed`).

use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

static DROP_RNG: AtomicU64 = AtomicU64::new(0x2545_F491_4F6C_DD1D);

#[inline]
fn splitmix_f64(seed: u64) -> f64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64
}

#[inline]
pub fn next_f64() -> f64 {
    let s = DROP_RNG.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    splitmix_f64(s)
}

#[inline]
fn next_int(bound: i32) -> i32 {
    ((next_f64() * bound as f64) as i32).clamp(0, bound.saturating_sub(1))
}

#[inline]
fn next_triangle(mode: f64, deviation: f64) -> f64 {
    mode + deviation * (next_f64() - next_f64())
}

/// Vanilla `new ItemEntity(level, x, y, z, stack)` default random velocity (`ItemEntity.java:69`).
#[inline]
pub fn default_item_vel() -> [f64; 3] {
    [next_f64() * 0.2 - 0.1, 0.2, next_f64() * 0.2 - 0.1]
}

/// Vanilla `Block.popResource` (`Block.java:455-462`): position within `+-0.25`
/// (minus `ItemEntity.height / 2 = 0.125`) and default `ItemEntity` velocity.
#[inline]
pub fn pop_resource_pos_vel(pos: BlockPos) -> ([f64; 3], [f64; 3]) {
    let at = [
        pos.x as f64 + 0.5 + (next_f64() - 0.5) * 0.5,
        pos.y as f64 + 0.5 + (next_f64() - 0.5) * 0.5 - 0.125,
        pos.z as f64 + 0.5 + (next_f64() - 0.5) * 0.5,
    ];
    (at, default_item_vel())
}

/// Vanilla `Containers.dropItemStack` (`Containers.java:32-49`):
/// splits `stack` into random chunks of `10..=30`, randomizes per-slot origin inside
/// `[0.125, 0.875] x [0.0, 0.75] x [0.125, 0.875]`, triangular velocity (`dev = 0.11485000171139836`),
/// and emits `(pos, vel, chunk)` with `pickupDelay = 0`.
pub fn for_each_container_drop(pos: BlockPos, stack: &Stack, mut emit: impl FnMut([f64; 3], [f64; 3], Stack)) {
    if stack.is_empty() {
        return;
    }
    const ITEM_WIDTH: f64 = 0.25;
    const CENTER_RANGE: f64 = 1.0 - ITEM_WIDTH;
    const HALF_SIZE: f64 = ITEM_WIDTH * 0.5;
    const TRI_DEV: f64 = 0.11485000171139836;
    let xo = pos.x as f64 + next_f64() * CENTER_RANGE + HALF_SIZE;
    let yo = pos.y as f64 + next_f64() * CENTER_RANGE;
    let zo = pos.z as f64 + next_f64() * CENTER_RANGE + HALF_SIZE;
    let mut left = stack.count;
    while left > 0 {
        let take = left.min(next_int(21) + 10);
        left -= take;
        let vel = [
            next_triangle(0.0, TRI_DEV),
            next_triangle(0.2, TRI_DEV),
            next_triangle(0.0, TRI_DEV),
        ];
        emit([xo, yo, zo], vel, stack.with_count(take));
    }
}

/// Vanilla `LivingEntity.createItemStackToDrop` (`LivingEntity.java:4180-4212`):
/// `randomly = false` throws forward along `(yaw, pitch)` with `0.02` spread and `0.1` Y jitter;
/// `randomly = true` (player death) scatters in a random direction with speed `0..0.5`, `vy = 0.2`.
pub fn player_drop_pos_vel(eye: [f64; 3], yaw_deg: f32, pitch_deg: f32, randomly: bool) -> ([f64; 3], [f64; 3]) {
    let at = [eye[0], eye[1] - 0.3, eye[2]];
    let vel = if randomly {
        let pow = next_f64() * 0.5;
        let dir = next_f64() * std::f64::consts::TAU;
        [-dir.sin() * pow, 0.2, dir.cos() * pow]
    } else {
        let (yaw, pitch) = (yaw_deg.to_radians() as f64, pitch_deg.to_radians() as f64);
        let (sin_x, cos_x) = pitch.sin_cos();
        let (sin_y, cos_y) = yaw.sin_cos();
        let dir = next_f64() * std::f64::consts::TAU;
        let pow2 = 0.02 * next_f64();
        [
            -sin_y * cos_x * 0.3 + dir.cos() * pow2,
            -sin_x * 0.3 + 0.1 + (next_f64() - next_f64()) * 0.1,
            cos_y * cos_x * 0.3 + dir.sin() * pow2,
        ]
    };
    (at, vel)
}

/// Vanilla `Item.Properties.fireResistant()` (`Items.java`): O(1) LUT indexed by item id.
#[inline]
pub fn is_fire_resistant(item: u32) -> bool {
    static LUT: OnceLock<Vec<bool>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let items = &rine_data::get().items;
        let mut v = vec![false; items.items.len()];
        for name in [
            "ancient_debris",
            "netherite_block",
            "netherite_ingot",
            "netherite_scrap",
            "netherite_sword",
            "netherite_shovel",
            "netherite_pickaxe",
            "netherite_axe",
            "netherite_hoe",
            "netherite_helmet",
            "netherite_chestplate",
            "netherite_leggings",
            "netherite_boots",
            "netherite_horse_armor",
            "netherite_spear",
            "netherite_nautilus_armor",
        ] {
            if let Some(it) = items.by_name(name) {
                if let Some(slot) = v.get_mut(it.id as usize) {
                    *slot = true;
                }
            }
        }
        v
    });
    tbl.get(item as usize).copied().unwrap_or(false)
}

/// Vanilla `BlockItem.onDestroyed` / `BundleItem.onDestroyed` -> `ItemUtils.onContainerDestroyed`:
/// emits each non-empty inner stack at `pos` with default `ItemEntity` velocity (`pickupDelay = 0`).
pub fn for_each_destroyed_container_item(pos: [f64; 3], stack: &Stack, mut emit: impl FnMut([f64; 3], [f64; 3], Stack)) {
    let cids = components::ids();
    if let Some(items) = stack.container_slots_exact() {
        for inner in items {
            if !inner.is_empty() {
                emit(pos, default_item_vel(), inner);
            }
        }
    }
    if let Some(items) = stack.item_list_stacks(cids.bundle_contents) {
        for inner in items {
            if !inner.is_empty() {
                emit(pos, default_item_vel(), inner);
            }
        }
    }
}

/// Vanilla `ExperienceOrb` water buoyancy, gravity, and nearest-player attraction (`ExperienceOrb.tick`).
#[inline]
pub fn apply_xp_orb_accel(pos: [f64; 3], vel: &mut [f64; 3], in_water: bool, no_gravity: bool, nearest_player: Option<[f64; 3]>) {
    if in_water {
        vel[0] *= 0.99;
        vel[1] = (vel[1] + 0.0005).min(0.06);
        vel[2] *= 0.99;
    } else if !no_gravity {
        vel[1] -= 0.03;
    }
    if let Some(ppos) = nearest_player {
        let (dx, dy, dz) = (ppos[0] - pos[0], ppos[1] + 0.81 - pos[1], ppos[2] - pos[2]);
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > 1e-8 && d2 < 64.0 {
            let dist = d2.sqrt();
            let power = 1.0 - dist / 8.0;
            let scale = power * power * 0.1 / dist;
            vel[0] += dx * scale;
            vel[1] += dy * scale;
            vel[2] += dz * scale;
        }
    }
}

/// Vanilla `ExperienceOrb` post-move drag and ground bounce.
#[inline]
pub fn apply_xp_orb_drag(vel: &mut [f64; 3], on_ground: bool, fall_speed: f64) {
    let fr = if on_ground { 0.6 * 0.98 } else { 0.98 };
    vel[0] *= fr;
    vel[1] *= 0.98;
    vel[2] *= fr;
    if on_ground && fall_speed < -0.03 {
        vel[1] = -fall_speed * 0.4;
    }
}

/// Vanilla `ItemEntity.tick` fluid drag/buoyancy and gravity (`ItemEntity.java:158-164`).
#[inline]
pub fn apply_item_fluid_step(vel: &mut [f64; 3], in_water: bool, water_h: f64, in_lava: bool, lava_h: f64, no_gravity: bool) {
    if in_water && water_h > 0.1 {
        vel[0] *= 0.99;
        if vel[1] < 0.06 {
            vel[1] += 0.0005;
        }
        vel[2] *= 0.99;
    } else if in_lava && lava_h > 0.1 {
        vel[0] *= 0.95;
        if vel[1] < 0.06 {
            vel[1] += 0.0005;
        }
        vel[2] *= 0.95;
    } else if !no_gravity {
        vel[1] -= 0.04;
    }
}

/// Vanilla `ItemEntity` post-move drag and ground bounce.
#[inline]
pub fn apply_item_drag(vel: &mut [f64; 3], on_ground: bool, ground_friction: f64) {
    let gf = if on_ground { 0.98 * ground_friction } else { 0.98 };
    vel[0] *= gf;
    vel[1] *= 0.98;
    vel[2] *= gf;
    if on_ground && vel[1] < 0.0 {
        vel[1] *= -0.5;
    }
}

/// Vanilla `DamageResistant.isResistantTo` (`minecraft:damage_resistant` component).
/// Checks explicit `damage_resistant` component override/removal, falling back to
/// built-in fireproof netherite items for fire/lava damage types.
#[inline]
pub fn stack_is_damage_resistant(stack: &crate::stack::Stack, damage_type: &str) -> bool {
    let c = crate::components::ids();
    if stack.is_component_removed(c.damage_resistant) {
        return false;
    }
    if let Some(tag) = stack.component_nbt(c.damage_resistant) {
        let types_tag = tag
            .get_str("types")
            .or_else(|| match tag {
                rine_protocol::nbt::Tag::String(s) => Some(s.as_str()),
                _ => None,
            })
            .unwrap_or("");
        let tag_name = types_tag.strip_prefix('#').unwrap_or(types_tag);
        let tag_short = tag_name.strip_prefix("minecraft:").unwrap_or(tag_name);
        let dt_short = damage_type.strip_prefix("minecraft:").unwrap_or(damage_type);
        if tag_short.is_empty() {
            return false;
        }
        return rine_data::get().registries.tag_contains("minecraft:damage_type", tag_short, dt_short);
    }
    let dt_short = damage_type.strip_prefix("minecraft:").unwrap_or(damage_type);
    if rine_data::get().items.get(stack.item).is_some_and(|i| i.name == "minecraft:nether_star") {
        return rine_data::get().registries.tag_contains("minecraft:damage_type", "is_explosion", dt_short);
    }
    if is_fire_resistant(stack.item) {
        return rine_data::get().registries.tag_contains("minecraft:damage_type", "is_fire", dt_short);
    }
    false
}

/// Vanilla `ItemEntity` hazard damage per tick (`CactusBlock`, `Entity.lavaHurt`, `BaseFireBlock`),
/// honoring `minecraft:damage_resistant`.
#[inline]
pub fn stack_hazard_damage(stack: &crate::stack::Stack, in_lava: bool, in_cactus: bool, in_fire: bool, in_soul_fire: bool) -> (i16, bool) {
    let mut dmg = if in_cactus && !stack_is_damage_resistant(stack, "cactus") { 1 } else { 0 };
    let mut lava_hurt = false;
    if in_lava && !stack_is_damage_resistant(stack, "lava") {
        dmg += 4;
        lava_hurt = true;
    }
    if in_soul_fire && !stack_is_damage_resistant(stack, "in_fire") {
        dmg += 2;
    } else if in_fire && !stack_is_damage_resistant(stack, "in_fire") {
        dmg += 1;
    }
    (dmg, lava_hurt)
}

/// Vanilla `ItemEntity` hazard damage per tick (`CactusBlock`, `Entity.lavaHurt`, `BaseFireBlock`).
/// Returns `(damage, lava_hurt)`. Fire-resistant items ignore lava/fire, but still take cactus damage.
#[inline]
pub fn item_hazard_damage(item_id: u32, in_lava: bool, in_cactus: bool, in_fire: bool, in_soul_fire: bool) -> (i16, bool) {
    let mut dmg = if in_cactus { 1 } else { 0 };
    let mut lava_hurt = false;
    if !is_fire_resistant(item_id) {
        if in_lava {
            dmg += 4;
            lava_hurt = true;
        }
        if in_soul_fire {
            dmg += 2;
        } else if in_fire {
            dmg += 1;
        }
    }
    (dmg, lava_hurt)
}

/// 2x2-block cell coordinate for item/orb/arrow spatial indexing.
#[inline]
pub fn item_cell(p: [f64; 3]) -> [i32; 3] {
    [(p[0] / 2.0).floor() as i32, (p[1] / 2.0).floor() as i32, (p[2] / 2.0).floor() as i32]
}

/// Sorted `(cell, list index)` spatial lookup for items, XP orbs, and arrows (zero per-cell alloc).
pub struct ItemIndex<'a> {
    pub cells: &'a [([i32; 3], usize)],
}

impl<'a> ItemIndex<'a> {
    #[inline]
    pub fn range(&self, lo: [i32; 3], hi: [i32; 3], mut f: impl FnMut(usize)) {
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    let key = [x, y, z];
                    let start = self.cells.partition_point(|(k, _)| *k < key);
                    for (k, i) in &self.cells[start..] {
                        if *k != key {
                            break;
                        }
                        f(*i);
                    }
                }
            }
        }
    }
}

/// Replacement state when a block is broken (`fluidState.createLegacyBlock()`):
/// waterlogged blocks leave a water source block behind, others leave air.
#[inline]
pub fn replacement_after_break(st: u16) -> u16 {
    static LUT: OnceLock<(Vec<bool>, u16)> = OnceLock::new();
    let (wl, water) = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let wl = (0..b.states.len()).map(|s| b.get_prop(s as u16, "waterlogged") == Some("true")).collect();
        (wl, b.default_state("minecraft:water"))
    });
    if wl.get(st as usize).copied().unwrap_or(false) { *water } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_drop_splits_into_10_to_30_chunks_with_vanilla_bounds() {
        rine_data::init();
        let cobble = rine_data::get().items.by_name("cobblestone").unwrap().id;
        let pos = BlockPos::new(10, 64, -20);
        for _ in 0..50 {
            let mut chunks = Vec::new();
            for_each_container_drop(pos, &Stack::new(cobble, 64), |at, vel, st| chunks.push((at, vel, st)));
            assert!(chunks.len() >= 3 && chunks.len() <= 7, "64 items split into 10..=30 chunks: got {}", chunks.len());
            let total: i32 = chunks.iter().map(|(_, _, s)| s.count).sum();
            assert_eq!(total, 64);
            let origin = chunks[0].0;
            assert!(origin[0] >= 10.125 && origin[0] <= 10.875);
            assert!(origin[1] >= 64.0 && origin[1] <= 64.75);
            assert!(origin[2] >= -19.875 && origin[2] <= -19.125);
            for (idx, (at, vel, s)) in chunks.iter().enumerate() {
                assert_eq!(*at, origin, "all split chunks from one slot share slot origin");
                assert!(s.count >= 1 && s.count <= 30);
                if idx + 1 < chunks.len() {
                    assert!(s.count >= 10, "non-final chunk must be 10..=30, got {}", s.count);
                }
                assert!(vel[0].abs() <= 0.115);
                assert!(vel[1] >= 0.085 && vel[1] <= 0.315);
                assert!(vel[2].abs() <= 0.115);
            }
        }
    }

    #[test]
    fn pop_resource_bounds_and_independent_axes() {
        let pos = BlockPos::new(5, 70, -3);
        let mut non_diag = 0usize;
        for _ in 0..64 {
            let (at, vel) = pop_resource_pos_vel(pos);
            assert!(at[0] >= 5.25 && at[0] <= 5.75);
            assert!(at[1] >= 70.125 && at[1] <= 70.625);
            assert!(at[2] >= -2.75 && at[2] <= -2.25);
            assert!(vel[0] >= -0.1 && vel[0] <= 0.1);
            assert_eq!(vel[1], 0.2);
            assert!(vel[2] >= -0.1 && vel[2] <= 0.1);
            if (vel[0] + vel[2]).abs() > 1e-4 {
                non_diag += 1;
            }
        }
        assert!(non_diag > 50, "block drop velocity axes must be independent, not diagonal");
    }

    #[test]
    fn player_drop_kinematics_forward_and_death() {
        let eye = [0.0, 65.62, 0.0];
        let (at, vel) = player_drop_pos_vel(eye, 0.0, 0.0, false);
        assert!((at[1] - 65.32).abs() < 1e-6);
        assert!(vel[2] > 0.25 && vel[2] < 0.35, "yaw=0 throws +z: {vel:?}");
        assert!(vel[0].abs() < 0.03);
        for _ in 0..32 {
            let (dat, dvel) = player_drop_pos_vel(eye, 0.0, 0.0, true);
            assert!((dat[1] - 65.32).abs() < 1e-6);
            assert_eq!(dvel[1], 0.2);
            let h = (dvel[0] * dvel[0] + dvel[2] * dvel[2]).sqrt();
            assert!(h <= 0.5001);
        }
    }

    #[test]
    fn fire_resistant_lut_and_hazard_damage_match_vanilla() {
        rine_data::init();
        let items = &rine_data::get().items;
        for name in [
            "ancient_debris",
            "netherite_block",
            "netherite_ingot",
            "netherite_scrap",
            "netherite_sword",
            "netherite_pickaxe",
            "netherite_helmet",
            "netherite_boots",
            "netherite_horse_armor",
            "netherite_spear",
            "netherite_nautilus_armor",
        ] {
            let id = items.by_name(name).unwrap_or_else(|| panic!("missing item {name}")).id;
            assert!(is_fire_resistant(id), "{name} must be fire resistant");
            assert_eq!(item_hazard_damage(id, true, false, true, true), (0, false));
            assert_eq!(item_hazard_damage(id, false, true, false, false), (1, false), "cactus hurts netherite");
        }
        let diamond = items.by_name("diamond").unwrap().id;
        assert!(!is_fire_resistant(diamond));
        assert_eq!(item_hazard_damage(diamond, true, false, false, false), (4, true));
        assert_eq!(item_hazard_damage(diamond, false, false, true, false), (1, false));
        assert_eq!(item_hazard_damage(diamond, false, false, false, true), (2, false));
        assert_eq!(item_hazard_damage(diamond, false, true, false, false), (1, false));
    }

    #[test]
    fn destroyed_container_spills_shulker_and_bundle_contents() {
        rine_data::init();
        let items = &rine_data::get().items;
        let cids = components::ids();
        let shulker_id = items.by_name("shulker_box").unwrap().id;
        let netherite_id = items.by_name("netherite_ingot").unwrap().id;
        let diamond_id = items.by_name("diamond").unwrap().id;

        let mut shulker = Stack::new(shulker_id, 1);
        shulker.set_component_nbt(cids.container, Stack::container_tag(&[Stack::new(netherite_id, 3), Stack::new(diamond_id, 7)]));
        let mut spilled = Vec::new();
        for_each_destroyed_container_item([1.5, 64.5, 2.5], &shulker, |at, _vel, s| spilled.push((at, s)));
        assert_eq!(spilled.len(), 2);
        assert_eq!(spilled[0].1.item, netherite_id);
        assert_eq!(spilled[0].1.count, 3);
        assert_eq!(spilled[1].1.item, diamond_id);
        assert_eq!(spilled[1].1.count, 7);

        let bundle_id = items.by_name("bundle").unwrap().id;
        let mut bundle = Stack::new(bundle_id, 1);
        bundle.set_component_nbt(cids.bundle_contents, Tag::List(vec![Stack::new(diamond_id, 5).to_nbt()]));
        let mut bspilled = Vec::new();
        for_each_destroyed_container_item([0.0, 64.0, 0.0], &bundle, |_, _, s| bspilled.push(s));
        assert_eq!(bspilled.len(), 1);
        assert_eq!(bspilled[0].item, diamond_id);
        assert_eq!(bspilled[0].count, 5);

        // Containers with slots beyond 27 (e.g. slot 30) must not be truncated.
        let mut big = Stack::new(shulker_id, 1);
        let mut slots = vec![Stack::EMPTY; 31];
        slots[0] = Stack::new(netherite_id, 1);
        slots[30] = Stack::new(diamond_id, 4);
        big.set_component_nbt(cids.container, Stack::container_tag(&slots));
        let mut big_spilled = Vec::new();
        for_each_destroyed_container_item([0.0, 64.0, 0.0], &big, |_, _, s| big_spilled.push(s));
        assert_eq!(big_spilled.len(), 2);
        assert_eq!((big_spilled[1].item, big_spilled[1].count), (diamond_id, 4));
    }

    #[test]
    fn replacement_after_break_preserves_waterlogged_source() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let water = b.default_state("minecraft:water");
        let wl_slab = b.parse_state("oak_slab[type=bottom,waterlogged=true]").unwrap();
        let dry_slab = b.parse_state("oak_slab[type=bottom,waterlogged=false]").unwrap();
        let wl_chest = b.parse_state("chest[waterlogged=true]").unwrap();
        assert_eq!(replacement_after_break(wl_slab), water);
        assert_eq!(replacement_after_break(wl_chest), water);
        assert_eq!(replacement_after_break(dry_slab), 0);
    }
}
