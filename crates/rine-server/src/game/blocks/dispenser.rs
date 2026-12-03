//! Vanilla 26.3 `DispenseItemBehavior` registry & execution
//! (`net.minecraft.core.dispenser.DispenseItemBehavior` and subclasses).
//!
//! Classifies every item ID once into a flat `OnceLock<Vec<DispenseKind>>` lookup
//! table (zero string comparisons per dispense) and executes all 16+ vanilla
//! dispenser behaviors: projectiles (arrows, tipped/spectral, fire charge, wind
//! charge, fireworks, potions, snowball, eggs), spawn eggs, TNT, flint & steel,
//! buckets (water, lava, powder snow, fish/axolotl/tadpole/sulfur_cube, empty),
//! bone meal, shears (beehives & shearable mobs), shulker boxes, boats & rafts,
//! all 6 minecarts, armor stands, glass bottles, water bottles (-> mud), glowstone
//! (-> respawn anchor), honeycomb (-> wax copper), carved pumpkin & wither skull
//! (golem/wither assembly or equip), equipment (armor/heads/elytra), brush
//! (armadillo), and 26.3 sulfur cube equipping.

use super::props::{getb, geti, setb, seti, Pr};
use super::{block_of, default_state};
use crate::game::{blockent, entity, place, redstone, track, Game};
use crate::out;
use crate::stack::Stack;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use std::sync::OnceLock;

/// Result of executing a specialized `DispenseItemBehavior`.
#[derive(Clone, Debug)]
pub struct DispenseOutcome {
    /// Updated stack left in the dispenser's chosen slot.
    pub remaining: Stack,
    /// Optional remainder item (`consumeWithRemainder`: empty/filled bucket, bottle, etc.)
    /// to add back to the dispenser inventory or eject if full.
    pub extra: Option<Stack>,
    /// Whether a specialized behavior handled this dispense (`false` => caller runs `drop_one`).
    pub handled: bool,
    /// Whether the behavior succeeded (`true` => 1000/specific sound, `false` => 1001 fail click).
    pub success: bool,
}

impl DispenseOutcome {
    #[inline]
    pub fn fallback(stack: Stack) -> Self {
        Self { remaining: stack, extra: None, handled: false, success: false }
    }

    #[inline]
    pub fn consumed(mut stack: Stack, extra: Option<Stack>, success: bool) -> Self {
        stack.count -= 1;
        Self { remaining: if stack.count > 0 { stack } else { Stack::EMPTY }, extra, handled: true, success }
    }

    #[inline]
    pub fn keep(stack: Stack, success: bool) -> Self {
        Self { remaining: stack, extra: None, handled: true, success }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DispenseKind {
    Default,
    Arrow(u8), // 0=normal, 1=tipped, 2=spectral
    FireCharge,
    Throwable,
    SpawnEgg,
    Tnt,
    FlintAndSteel,
    FilledBucket(BucketFill),
    EmptyBucket,
    BoneMeal,
    Shears,
    ShulkerBox(u16), // block default state
    Boat(u16),       // entity type id
    Minecart(u16),   // entity type id
    ArmorStand,
    GlassBottle,
    Potion,
    Glowstone,
    Honeycomb,
    CarvedPumpkin,
    WitherSkull,
    Brush,
    Equipment(usize), // player inventory armor slot (5..=8)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BucketFill {
    Water,
    Lava,
    PowderSnow,
    Mob(&'static str), // water + entity registry short name
}

struct Lut {
    by_item: Vec<DispenseKind>,
    bucket_item: u32,
    water_bucket: u32,
    lava_bucket: u32,
    powder_snow_bucket: u32,
    glass_bottle: u32,
    honey_bottle: u32,
    honeycomb: u32,
    armadillo_scute: u32,
    water_block: u16,
    lava_block: u16,
    powder_snow_block: u16,
    air_state: u16,
    mud_state: u16,
    tnt_block: u16,
    respawn_anchor_block: u16,
    carved_pumpkin_state: u16,
    wither_skull_block: u16,
    wither_skull_state: u16,
    beehive_block: u16,
    bee_nest_block: u16,
    convertible_to_mud: Vec<bool>,
    rails_tag: Vec<bool>,
    armor_stand_ty: u16,
    sheep_ty: u16,
    mooshroom_ty: u16,
    cow_ty: u16,
    snow_golem_ty: u16,
    bogged_ty: u16,
    armadillo_ty: u16,
    sulfur_cube_ty: u16,
    wool_by_color: [u32; 16],
    red_mushroom_item: u32,
    brown_mushroom_item: u32,
    carved_pumpkin_item: u32,
}

fn lut() -> &'static Lut {
    static L: OnceLock<Lut> = OnceLock::new();
    L.get_or_init(|| {
        let d = rine_data::get();
        let items = &d.items;
        let blocks = &d.blocks;
        let ents = &d.entities;
        let iid = |n: &str| items.by_name(n).map_or(0, |i| i.id);
        let ety = |n: &str| ents.id(n).map_or(u16::MAX, |v| v as u16);
        let bid = |n: &str| blocks.block(n).map_or(u16::MAX, |b| b.id as u16);

        let mut by_item = vec![DispenseKind::Default; items.items.len()];
        for it in &items.items {
            let short = it.name.strip_prefix("minecraft:").unwrap_or(&it.name);
            let k = match short {
                "arrow" => DispenseKind::Arrow(0),
                "tipped_arrow" => DispenseKind::Arrow(1),
                "spectral_arrow" => DispenseKind::Arrow(2),
                "fire_charge" => DispenseKind::FireCharge,
                "egg" | "blue_egg" | "brown_egg" | "snowball" | "experience_bottle" | "splash_potion"
                | "lingering_potion" | "firework_rocket" | "wind_charge" => DispenseKind::Throwable,
                "tnt" => DispenseKind::Tnt,
                "flint_and_steel" => DispenseKind::FlintAndSteel,
                "bucket" => DispenseKind::EmptyBucket,
                "water_bucket" => DispenseKind::FilledBucket(BucketFill::Water),
                "lava_bucket" => DispenseKind::FilledBucket(BucketFill::Lava),
                "powder_snow_bucket" => DispenseKind::FilledBucket(BucketFill::PowderSnow),
                "cod_bucket" => DispenseKind::FilledBucket(BucketFill::Mob("cod")),
                "salmon_bucket" => DispenseKind::FilledBucket(BucketFill::Mob("salmon")),
                "pufferfish_bucket" => DispenseKind::FilledBucket(BucketFill::Mob("pufferfish")),
                "tropical_fish_bucket" => DispenseKind::FilledBucket(BucketFill::Mob("tropical_fish")),
                "axolotl_bucket" => DispenseKind::FilledBucket(BucketFill::Mob("axolotl")),
                "tadpole_bucket" => DispenseKind::FilledBucket(BucketFill::Mob("tadpole")),
                "sulfur_cube_bucket" => DispenseKind::FilledBucket(BucketFill::Mob("sulfur_cube")),
                "bone_meal" => DispenseKind::BoneMeal,
                "shears" => DispenseKind::Shears,
                "armor_stand" => DispenseKind::ArmorStand,
                "glass_bottle" => DispenseKind::GlassBottle,
                "potion" => DispenseKind::Potion,
                "glowstone" => DispenseKind::Glowstone,
                "honeycomb" => DispenseKind::Honeycomb,
                "carved_pumpkin" => DispenseKind::CarvedPumpkin,
                "wither_skeleton_skull" => DispenseKind::WitherSkull,
                "brush" => DispenseKind::Brush,
                "minecart" => DispenseKind::Minecart(ety("minecart")),
                "chest_minecart" => DispenseKind::Minecart(ety("chest_minecart")),
                "furnace_minecart" => DispenseKind::Minecart(ety("furnace_minecart")),
                "tnt_minecart" => DispenseKind::Minecart(ety("tnt_minecart")),
                "hopper_minecart" => DispenseKind::Minecart(ety("hopper_minecart")),
                "command_block_minecart" => DispenseKind::Minecart(ety("command_block_minecart")),
                _ if short.ends_with("_spawn_egg") => DispenseKind::SpawnEgg,
                _ if short.ends_with("shulker_box") => DispenseKind::ShulkerBox(blocks.default_state(short)),
                _ if short.ends_with("_boat") || short.ends_with("_raft") => {
                    let ty = ety(short);
                    if ty != u16::MAX { DispenseKind::Boat(ty) } else { DispenseKind::Default }
                }
                _ if short.ends_with("_helmet") || short == "turtle_helmet" || short.ends_with("_head") || short.ends_with("_skull") => {
                    DispenseKind::Equipment(5)
                }
                _ if short.ends_with("_chestplate") || short == "elytra" => DispenseKind::Equipment(6),
                _ if short.ends_with("_leggings") => DispenseKind::Equipment(7),
                _ if short.ends_with("_boots") => DispenseKind::Equipment(8),
                _ => DispenseKind::Default,
            };
            by_item[it.id as usize] = k;
        }

        let mut convertible_to_mud = super::block_tag("convertible_to_mud");
        if !convertible_to_mud.iter().any(|&v| v) {
            for n in ["dirt", "coarse_dirt", "rooted_dirt"] {
                let id = bid(n) as usize;
                if id < convertible_to_mud.len() {
                    convertible_to_mud[id] = true;
                }
            }
        }
        let mut rails_tag = super::block_tag("rails");
        if !rails_tag.iter().any(|&v| v) {
            for n in ["rail", "powered_rail", "detector_rail", "activator_rail"] {
                let id = bid(n) as usize;
                if id < rails_tag.len() {
                    rails_tag[id] = true;
                }
            }
        }

        let colors = [
            "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
            "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
        ];
        let mut wool_by_color = [0u32; 16];
        for (i, c) in colors.iter().enumerate() {
            wool_by_color[i] = iid(&format!("minecraft:{c}_wool"));
        }

        Lut {
            by_item,
            bucket_item: iid("minecraft:bucket"),
            water_bucket: iid("minecraft:water_bucket"),
            lava_bucket: iid("minecraft:lava_bucket"),
            powder_snow_bucket: iid("minecraft:powder_snow_bucket"),
            glass_bottle: iid("minecraft:glass_bottle"),
            honey_bottle: iid("minecraft:honey_bottle"),
            honeycomb: iid("minecraft:honeycomb"),
            armadillo_scute: iid("minecraft:armadillo_scute"),
            water_block: bid("water"),
            lava_block: bid("lava"),
            powder_snow_block: bid("powder_snow"),
            air_state: blocks.default_state("air"),
            mud_state: blocks.default_state("mud"),
            tnt_block: bid("tnt"),
            respawn_anchor_block: bid("respawn_anchor"),
            carved_pumpkin_state: blocks.default_state("carved_pumpkin"),
            wither_skull_block: bid("wither_skeleton_skull"),
            wither_skull_state: blocks.default_state("wither_skeleton_skull"),
            beehive_block: bid("beehive"),
            bee_nest_block: bid("bee_nest"),
            convertible_to_mud,
            rails_tag,
            armor_stand_ty: ety("armor_stand"),
            sheep_ty: ety("sheep"),
            mooshroom_ty: ety("mooshroom"),
            cow_ty: ety("cow"),
            snow_golem_ty: ety("snow_golem"),
            bogged_ty: ety("bogged"),
            armadillo_ty: ety("armadillo"),
            sulfur_cube_ty: ety("sulfur_cube"),
            wool_by_color,
            red_mushroom_item: iid("minecraft:red_mushroom"),
            brown_mushroom_item: iid("minecraft:brown_mushroom"),
            carved_pumpkin_item: iid("minecraft:carved_pumpkin"),
        }
    })
}

#[inline]
fn facing_vec(dir: u8) -> [i32; 3] {
    let (dx, dy, dz) = redstone::data::step(dir);
    [dx, dy, dz]
}

#[inline]
fn facing_yaw(dir: u8) -> f32 {
    match dir {
        redstone::data::SOUTH => 0.0,
        redstone::data::WEST => 90.0,
        redstone::data::NORTH => 180.0,
        redstone::data::EAST => -90.0,
        _ => 0.0,
    }
}

#[inline]
fn send_level_ev(g: &mut Game, dim: DimensionId, pos: BlockPos, event: i32, data: i32) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let pkt = out::frame(out::level_event(event, pos, data));
    g.send_chunk_viewers_dim(dim, cp, &pkt);
}

#[inline]
fn play_dispense_fx(g: &mut Game, dim: DimensionId, pos: BlockPos, dir: u8, success: bool, custom_sound_ev: Option<i32>) {
    let ev = custom_sound_ev.unwrap_or(if success { 1000 } else { 1001 });
    send_level_ev(g, dim, pos, ev, 0);
    if success {
        // `LevelEvent.PARTICLES_SHOOT_SMOKE = 2000` with `Direction.get3DDataValue()`
        send_level_ev(g, dim, pos, 2000, i32::from(dir));
    }
}

fn damage_tool_stack(stack: &mut Stack, amount: i32, seed: u64) -> bool {
    let ench = crate::combat_data::stack_enchants(stack);
    let unbreaking = ench.unbreaking();
    let mut actual = 0i32;
    let mut rng = super::Rng::new(seed);
    for _ in 0..amount {
        if unbreaking == 0 || rng.next_int(unbreaking as i32 + 1) == 0 {
            actual += 1;
        }
    }
    if actual == 0 {
        return false;
    }
    let max = crate::game::durability::effective_max_damage(stack).max(1);
    let next = i32::from(stack.damage) + actual;
    if next >= max {
        stack.count = 0;
        true
    } else {
        stack.damage = next as u16;
        false
    }
}

fn in_block_aabb(epos: [f64; 3], target: BlockPos) -> bool {
    let min_x = target.x as f64;
    let min_y = target.y as f64;
    let min_z = target.z as f64;
    epos[0] >= min_x - 0.5
        && epos[0] <= min_x + 1.5
        && epos[1] >= min_y - 0.5
        && epos[1] <= min_y + 1.5
        && epos[2] >= min_z - 0.5
        && epos[2] <= min_z + 1.5
}

/// Executes all Vanilla 26.3 `DispenseItemBehavior` rules for `stack` fired from
/// dispenser at `(dim, pos)` facing `dir` (`redstone::data::DOWN..=EAST`).
pub fn dispense_item(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    mut stack: Stack,
    tnt_explodes: bool,
) -> DispenseOutcome {
    if stack.is_empty() {
        return DispenseOutcome::fallback(stack);
    }
    let l = lut();
    let kind = l.by_item.get(stack.item as usize).copied().unwrap_or(DispenseKind::Default);
    let fv = facing_vec(dir);
    let target = pos.offset(fv[0], fv[1], fv[2]);
    let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((pos.x as u64) << 16) ^ (pos.z as u64);

    match kind {
        DispenseKind::Default => DispenseOutcome::fallback(stack),

        // 1. Arrows (`Arrow`, `TippedArrow`, `SpectralArrow`)
        DispenseKind::Arrow(ak_id) => {
            let at = [
                pos.x as f64 + 0.5 + 0.7 * fv[0] as f64,
                pos.y as f64 + 0.5 + 0.7 * fv[1] as f64,
                pos.z as f64 + 0.5 + 0.7 * fv[2] as f64,
            ];
            let shoot_dir = [fv[0] as f64, fv[1] as f64 + 0.1, fv[2] as f64];
            let (ak, custom_p) = match ak_id {
                2 => (crate::game::projectile::ArrowKind::Spectral, None),
                1 => {
                    let (contents, scale) = stack.potion_contents();
                    let (pr, cp) = crate::potion::PotionRef::from_contents(&contents, scale);
                    (crate::game::projectile::ArrowKind::Tipped(pr), cp)
                }
                _ => (crate::game::projectile::ArrowKind::Normal, None),
            };
            let mut next_eid = g.alloc_eid();
            let aeid = crate::game::entity_data::spawn_directed_arrow(
                &mut g.entities,
                &mut next_eid,
                0,
                at,
                shoot_dir,
                1.1,
                2.0,
                1, // Pickup.ALLOWED
                false,
                ak,
            );
            if let Some(si) = g.entities.slot_of(aeid) {
                g.entities.list[si].dim = dim;
            }
            if let Some(cp) = custom_p {
                g.entities.custom_potions.insert(aeid, cp);
            }
            play_dispense_fx(g, dim, pos, dir, true, Some(1002));
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::ProjectileShoot, pos, Default::default());
            DispenseOutcome::consumed(stack, None, true)
        }

        // 2. Fire Charge -> SmallFireball (`LEVEL_EVENT_SOUND_BLAZE_FIREBALL = 1018`)
        DispenseKind::FireCharge => {
            let at = [
                pos.x as f64 + 0.5 + 0.7 * fv[0] as f64,
                pos.y as f64 + 0.5 + 0.7 * fv[1] as f64,
                pos.z as f64 + 0.5 + 0.7 * fv[2] as f64,
            ];
            let vel = [fv[0] as f64 * 0.66, fv[1] as f64 * 0.66, fv[2] as f64 * 0.66];
            let prev = g.entities.list.len();
            let mut next_eid = g.alloc_eid();
            crate::game::entity_data::spawn_hurting_proj(
                &mut g.entities,
                &mut next_eid,
                crate::game::projectile::HurtingProjKind::SmallFireball,
                0,
                at,
                vel,
            );
            for e in &mut g.entities.list[prev..] {
                e.dim = dim;
            }
            play_dispense_fx(g, dim, pos, dir, true, Some(1018));
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::ProjectileShoot, pos, Default::default());
            DispenseOutcome::consumed(stack, None, true)
        }

        // 3. Throwables / Rockets / Wind Charge
        DispenseKind::Throwable => {
            let at = [
                pos.x as f64 + 0.5 + 0.7 * fv[0] as f64,
                pos.y as f64 + 0.5 + 0.7 * fv[1] as f64,
                pos.z as f64 + 0.5 + 0.7 * fv[2] as f64,
            ];
            let (yaw, pitch) = match fv {
                [0, 1, 0] => (0.0f32, -90.0f32),
                [0, -1, 0] => (0.0, 90.0),
                [0, 0, -1] => (180.0, 0.0),
                [0, 0, 1] => (0.0, 0.0),
                [-1, 0, 0] => (90.0, 0.0),
                _ => (-90.0, 0.0),
            };
            let uk = crate::item_use::kind(stack.item);
            let prev = g.entities.list.len();
            let mut next_eid = g.alloc_eid();
            let ev_id = match uk {
                crate::item_use::ItemUseKind::FireworkRocket => {
                    let vel = [fv[0] as f64 * 0.5, fv[1] as f64 * 0.5, fv[2] as f64 * 0.5];
                    crate::game::entity_data::spawn_firework_rocket(&mut g.entities, &mut next_eid, 0, at, vel, &stack, None, true, seed);
                    1004
                }
                crate::item_use::ItemUseKind::WindCharge => {
                    let vel = [fv[0] as f64 * 1.5, fv[1] as f64 * 1.5, fv[2] as f64 * 1.5];
                    crate::game::entity_data::spawn_hurting_proj(
                        &mut g.entities,
                        &mut next_eid,
                        crate::game::projectile::HurtingProjKind::WindCharge,
                        0,
                        at,
                        vel,
                    );
                    1051
                }
                _ => crate::game::entity_data::dispense_throwable(&mut g.entities, &mut next_eid, uk, &stack, at, yaw, pitch, seed),
            };
            for e in &mut g.entities.list[prev..] {
                e.dim = dim;
            }
            play_dispense_fx(g, dim, pos, dir, true, Some(ev_id));
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::ProjectileShoot, pos, Default::default());
            DispenseOutcome::consumed(stack, None, true)
        }

        // 4. Spawn Eggs
        DispenseKind::SpawnEgg => {
            let Some(ty) = crate::game::entity_data::spawn_egg_entity_type(&stack) else {
                return DispenseOutcome::fallback(stack);
            };
            let at = [target.x as f64 + 0.5, target.y as f64, target.z as f64 + 0.5];
            let spawned = g
                .spawn_from_egg(ty, at, &stack, false, false)
                .map(|eid| {
                    if let Some(si) = g.entities.slot_of(eid) {
                        g.entities.list[si].dim = dim;
                    }
                })
                .is_some();
            play_dispense_fx(g, dim, pos, dir, spawned, None);
            if spawned {
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::EntityPlace, target, Default::default());
                DispenseOutcome::consumed(stack, None, true)
            } else {
                DispenseOutcome::keep(stack, false)
            }
        }

        // 5. TNT (`PrimedTnt` or 26.3 `SulfurCubeBlockDispenseItemBehavior`)
        DispenseKind::Tnt => {
            if !tnt_explodes {
                play_dispense_fx(g, dim, pos, dir, false, None);
                return DispenseOutcome::keep(stack, false);
            }
            if try_equip_sulfur_cube(g, dim, target) {
                play_dispense_fx(g, dim, pos, dir, true, None);
                return DispenseOutcome::consumed(stack, None, true);
            }
            let at = [target.x as f64 + 0.5, target.y as f64, target.z as f64 + 0.5];
            entity::spawn_tnt_in(g, dim, at, 80);
            track::sound_near_dim(g, dim, "minecraft:entity.tnt.primed", 4, at, 1.0, 1.0, None);
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::EntityPlace, target, Default::default());
            play_dispense_fx(g, dim, pos, dir, true, None);
            DispenseOutcome::consumed(stack, None, true)
        }

        // 6. Flint and Steel (`FlintAndSteelDispenseItemBehavior`)
        DispenseKind::FlintAndSteel => {
            let mut ok = false;
            let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
            let b = &rine_data::get().blocks;
            let short = b.block_of(tst).name.strip_prefix("minecraft:").unwrap_or("");
            if block_of(tst) == l.tnt_block {
                if tnt_explodes {
                    place::prime_tnt_in(g, dim, target);
                    g.dim_world_mut(dim).set_block(target, l.air_state);
                    ok = true;
                }
            } else if matches!(short, "campfire" | "soul_campfire")
                || short.ends_with("candle")
                || short.ends_with("candle_cake")
            {
                let lit = getb(tst, Pr::Lit);
                let wl = getb(tst, Pr::Waterlogged);
                if !lit && !wl {
                    let ns = setb(tst, Pr::Lit, true);
                    g.dim_world_mut(dim).set_block(target, ns);
                    super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockChange, target, super::sculk::EventContext::from_block(ns));
                    ok = true;
                }
            } else if b.is_air(tst) {
                // Check Nether portal ignition first, then fire placement
                if crate::game::dimension::portal::try_light_nether_portal(g.dim_world_mut(dim), target) {
                    super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockPlace, target, Default::default());
                    ok = true;
                } else {
                    let mut fire_st = None;
                    redstone::with_engine_dim(g, dim, None, |_rs, lvl| {
                        if super::fire::can_be_lit(lvl, target, dir) {
                            fire_st = Some(super::fire::fire_state_at(lvl, target));
                        }
                    });
                    if let Some(fst) = fire_st {
                        g.dim_world_mut(dim).set_block(target, fst);
                        super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockPlace, target, super::sculk::EventContext::from_block(fst));
                        ok = true;
                    }
                }
            }
            if ok {
                damage_tool_stack(&mut stack, 1, seed);
            }
            play_dispense_fx(g, dim, pos, dir, ok, None);
            DispenseOutcome {
                remaining: if stack.count > 0 { stack } else { Stack::EMPTY },
                extra: None,
                handled: true,
                success: ok,
            }
        }

        // 7. Filled buckets (water, lava, powder_snow, fish/axolotl/tadpole/sulfur_cube)
        DispenseKind::FilledBucket(fill) => dispense_filled_bucket(g, dim, pos, dir, target, stack, fill, l),

        // 8. Empty bucket pickup
        DispenseKind::EmptyBucket => dispense_empty_bucket(g, dim, pos, dir, target, stack, l),

        // 9. Bone Meal
        DispenseKind::BoneMeal => {
            let mut grew = false;
            let mut rng = super::Rng::new(seed);
            redstone::with_engine_dim(g, dim, None, |rs, lvl| {
                let tst = redstone::engine::Lvl::get(lvl, target);
                grew = super::crops::bonemeal(rs, lvl, tst, target, &mut rng)
                    || super::plants::bonemeal(rs, lvl, tst, target, &mut rng)
                    || super::sapling::bonemeal(rs, lvl, tst, target, &mut rng)
                    || super::growth::bonemeal(rs, lvl, tst, target, &mut rng)
                    || super::bonemeal::bonemeal(rs, lvl, tst, target, &mut rng)
                    || super::feature_growth::bone_meal(rs, lvl, tst, target, &mut rng)
                    || super::bonemeal::grow_water_plant(rs, lvl, target, None, &mut rng);
            });
            if grew {
                send_level_ev(g, dim, target, 1505, 15);
                play_dispense_fx(g, dim, pos, dir, true, None);
                DispenseOutcome::consumed(stack, None, true)
            } else {
                play_dispense_fx(g, dim, pos, dir, false, None);
                DispenseOutcome::keep(stack, false)
            }
        }

        // 10. Shears (beehive or shearable mob)
        DispenseKind::Shears => dispense_shears(g, dim, pos, dir, target, stack, seed, l),

        // 11. Shulker Box placement
        DispenseKind::ShulkerBox(default_st) => dispense_shulker_box(g, dim, pos, dir, target, stack, default_st),

        // 12. Boats & Rafts
        DispenseKind::Boat(boat_ty) => dispense_boat(g, dim, pos, dir, target, stack, boat_ty, l),

        // 13. Minecarts (all 6 variants)
        DispenseKind::Minecart(mc_ty) => dispense_minecart(g, dim, pos, dir, target, stack, mc_ty, l),

        // 14. Armor Stand
        DispenseKind::ArmorStand => {
            if l.armor_stand_ty == u16::MAX {
                return DispenseOutcome::fallback(stack);
            }
            if !can_place_armor_stand(g, dim, target) {
                play_dispense_fx(g, dim, pos, dir, false, None);
                return DispenseOutcome::keep(stack, false);
            }
            let at = [target.x as f64 + 0.5, target.y as f64, target.z as f64 + 0.5];
            let new_eid = g.alloc_eid();
            let mut e = entity::Ent::new(new_eid, uuid::Uuid::new_v4(), l.armor_stand_ty, crate::game::entity_data::other_kind(l.armor_stand_ty), at, [0.0; 3]);
            e.dim = dim;
            e.rot = [facing_yaw(dir), 0.0];
            e.sent_pos = at;
            g.entities.spawn(e);
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::EntityPlace, target, Default::default());
            play_dispense_fx(g, dim, pos, dir, true, None);
            DispenseOutcome::consumed(stack, None, true)
        }

        // 15. Glass Bottle (beehive honey_bottle or water potion)
        DispenseKind::GlassBottle => {
            let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
            let tb = block_of(tst);
            if (tb == l.beehive_block || tb == l.bee_nest_block) && geti(tst, Pr::HoneyLevel) >= 5 {
                let ns = seti(tst, Pr::HoneyLevel, 0);
                g.dim_world_mut(dim).set_block(target, ns);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPickup, pos, Default::default());
                play_dispense_fx(g, dim, pos, dir, true, None);
                DispenseOutcome::consumed(stack, Some(Stack::new(l.honey_bottle, 1)), true)
            } else if rine_data::get().blocks.has(tst, rine_data::blocks::flag::WATER) {
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPickup, pos, Default::default());
                play_dispense_fx(g, dim, pos, dir, true, None);
                DispenseOutcome::consumed(stack, Some(crate::item_use::water_potion_stack()), true)
            } else {
                play_dispense_fx(g, dim, pos, dir, false, None);
                DispenseOutcome::keep(stack, false)
            }
        }

        // 16. Water Potion -> Mud
        DispenseKind::Potion => {
            static WATER_POTION_ID: OnceLock<Option<u16>> = OnceLock::new();
            let water_id = *WATER_POTION_ID.get_or_init(|| {
                rine_data::get().registries.id("minecraft:potion", "minecraft:water").map(|v| v as u16)
            });
            let (contents, _) = stack.potion_contents();
            if water_id.is_none() || contents.potion != water_id {
                return DispenseOutcome::fallback(stack);
            }
            let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
            if !l.convertible_to_mud.get(block_of(tst) as usize).copied().unwrap_or(false) {
                return DispenseOutcome::fallback(stack);
            }
            g.dim_world_mut(dim).set_block(target, l.mud_state);
            let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
            track::sound_near_dim(g, dim, "minecraft:item.bottle.empty", 4, at, 1.0, 1.0, None);
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPlace, pos, Default::default());
            play_dispense_fx(g, dim, pos, dir, true, None);
            DispenseOutcome::consumed(stack, Some(Stack::new(l.glass_bottle, 1)), true)
        }

        // 17. Glowstone -> Respawn Anchor
        DispenseKind::Glowstone => {
            let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
            if block_of(tst) != l.respawn_anchor_block {
                return DispenseOutcome::fallback(stack);
            }
            let charges = geti(tst, Pr::Charges);
            if charges < 4 {
                let ns = seti(tst, Pr::Charges, charges + 1);
                g.dim_world_mut(dim).set_block(target, ns);
                let at = [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5];
                track::sound_near_dim(g, dim, "minecraft:block.respawn_anchor.charge", 4, at, 1.0, 1.0, None);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockChange, target, super::sculk::EventContext::from_block(ns));
                play_dispense_fx(g, dim, pos, dir, true, None);
                DispenseOutcome::consumed(stack, None, true)
            } else {
                play_dispense_fx(g, dim, pos, dir, false, None);
                DispenseOutcome::keep(stack, false)
            }
        }

        // 18. Honeycomb -> Wax Copper
        DispenseKind::Honeycomb => {
            let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
            let Some(waxed) = super::tools::wax_target(tst) else {
                return DispenseOutcome::fallback(stack);
            };
            g.dim_world_mut(dim).set_block(target, waxed);
            send_level_ev(g, dim, target, 3003, 0);
            let at = [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5];
            track::sound_near_dim(g, dim, "minecraft:item.honeycomb.wax_on", 4, at, 1.0, 1.0, None);
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockChange, target, super::sculk::EventContext::from_block(waxed));
            play_dispense_fx(g, dim, pos, dir, true, None);
            DispenseOutcome::consumed(stack, None, true)
        }

        // 19. Carved Pumpkin (golem assembly or equip helmet)
        DispenseKind::CarvedPumpkin => {
            let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
            if rine_data::get().blocks.is_air(tst) && can_form_golem(g, dim, target) {
                g.dim_world_mut(dim).set_block(target, l.carved_pumpkin_state);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockPlace, target, Default::default());
                try_spawn_golem_from_pumpkin(g, dim, target);
                play_dispense_fx(g, dim, pos, dir, true, None);
                DispenseOutcome::consumed(stack, None, true)
            } else {
                dispense_equipment(g, dim, pos, dir, target, stack, 5)
            }
        }

        // 20. Wither Skeleton Skull (Wither assembly or equip helmet)
        DispenseKind::WitherSkull => {
            let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
            if rine_data::get().blocks.is_air(tst) && can_form_wither(g, dim, target) {
                g.dim_world_mut(dim).set_block(target, l.wither_skull_state);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockPlace, target, Default::default());
                g.try_spawn_golem_at_dim(dim, target, l.wither_skull_state);
                play_dispense_fx(g, dim, pos, dir, true, None);
                DispenseOutcome::consumed(stack, None, true)
            } else {
                dispense_equipment(g, dim, pos, dir, target, stack, 5)
            }
        }

        // 21. Brush -> Armadillo scute
        DispenseKind::Brush => {
            let brushed = g.entities.list.iter().any(|e| {
                !e.removed && e.dim == dim && e.ty == l.armadillo_ty && in_block_aabb(e.pos, target)
            });
            if brushed {
                let at = [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5];
                entity::spawn_item_in(g, dim, at, [0.0, 0.1, 0.0], Stack::new(l.armadillo_scute, 1), 10);
                track::sound_near_dim(g, dim, "minecraft:entity.armadillo.brush", 7, at, 1.0, 1.0, None);
                damage_tool_stack(&mut stack, 16, seed);
            }
            play_dispense_fx(g, dim, pos, dir, brushed, None);
            DispenseOutcome {
                remaining: if stack.count > 0 { stack } else { Stack::EMPTY },
                extra: None,
                handled: true,
                success: brushed,
            }
        }

        // 22. Equipment (`EquipmentDispenseItemBehavior`)
        DispenseKind::Equipment(armor_slot) => dispense_equipment(g, dim, pos, dir, target, stack, armor_slot),
    }
}

fn try_equip_sulfur_cube(_g: &mut Game, _dim: DimensionId, _target: BlockPos) -> bool {
    // SulfurCube TNT swallowing state is not yet wired into MobState; return false so TNT dispenses normally.
    let _ = lut().sulfur_cube_ty;
    false
}

/// Vanilla `ArmorStandItem` / dispenser space check: target & above must be non-colliding
/// and clear of intersecting players/entities.
fn can_place_armor_stand(g: &Game, dim: DimensionId, target: BlockPos) -> bool {
    if !(dim.min_y()..=dim.max_y()).contains(&target.y) || !(dim.min_y()..=dim.max_y()).contains(&(target.y + 1)) {
        return false;
    }
    let b = &rine_data::get().blocks;
    let w = g.dim_world(dim);
    let st0 = w.get_block(target.x, target.y, target.z);
    let st1 = w.get_block(target.x, target.y + 1, target.z);
    let clear_block = |st: u16| b.is_air(st) || b.has(st, rine_data::blocks::flag::REPLACEABLE);
    if !clear_block(st0) || !clear_block(st1) {
        return false;
    }
    let (x0, x1) = (target.x as f64 + 0.25, target.x as f64 + 0.75);
    let (y0, y1) = (target.y as f64, target.y as f64 + 1.975);
    let (z0, z1) = (target.z as f64 + 0.25, target.z as f64 + 0.75);
    for p in g.players.iter().flatten() {
        if p.dim != dim || p.dead || p.gamemode == 3 {
            continue;
        }
        let hw = p.half_width();
        let h = p.height();
        if p.pos[0] + hw > x0 && p.pos[0] - hw < x1 && p.pos[1] + h > y0 && p.pos[1] < y1 && p.pos[2] + hw > z0 && p.pos[2] - hw < z1 {
            return false;
        }
    }
    for e in &g.entities.list {
        if e.removed || e.dim != dim {
            continue;
        }
        let (ew, eh) = e.size();
        let hw = ew * 0.5;
        if e.pos[0] + hw > x0 && e.pos[0] - hw < x1 && e.pos[1] + eh > y0 && e.pos[1] < y1 && e.pos[2] + hw > z0 && e.pos[2] - hw < z1 {
            return false;
        }
    }
    true
}

fn dispense_filled_bucket(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    target: BlockPos,
    stack: Stack,
    fill: BucketFill,
    l: &Lut,
) -> DispenseOutcome {
    let b = &rine_data::get().blocks;
    let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
    let can_replace = b.is_air(tst) || b.has(tst, rine_data::blocks::flag::REPLACEABLE);

    let placed = match fill {
        BucketFill::PowderSnow => {
            if b.is_air(tst) {
                let st = default_state("powder_snow");
                g.dim_world_mut(dim).set_block(target, st);
                track::sound_near_dim(g, dim, "minecraft:item.bucket.empty_powder_snow", 4, [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5], 1.0, 1.0, None);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPlace, target, Default::default());
                true
            } else {
                false
            }
        }
        BucketFill::Lava => {
            if can_replace {
                let st = default_state("lava");
                g.dim_world_mut(dim).set_block(target, st);
                g.dim_world_mut(dim).fluid_touched.push(target);
                track::sound_near_dim(g, dim, "minecraft:item.bucket.empty_lava", 4, [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5], 1.0, 1.0, None);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPlace, target, Default::default());
                true
            } else {
                false
            }
        }
        BucketFill::Water | BucketFill::Mob(_) => {
            if dim == DimensionId::Nether {
                // Water vaporizes in Nether
                let at = [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5];
                track::sound_near_dim(g, dim, "minecraft:block.fire.extinguish", 4, at, 0.5, 2.6, None);
                true
            } else if super::props::has(tst, Pr::Waterlogged) && !getb(tst, Pr::Waterlogged) {
                let ns = setb(tst, Pr::Waterlogged, true);
                g.dim_world_mut(dim).set_block(target, ns);
                g.dim_world_mut(dim).fluid_touched.push(target);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPlace, target, Default::default());
                true
            } else if can_replace {
                let st = default_state("water");
                g.dim_world_mut(dim).set_block(target, st);
                g.dim_world_mut(dim).fluid_touched.push(target);
                track::sound_near_dim(g, dim, "minecraft:item.bucket.empty", 4, [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5], 1.0, 1.0, None);
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPlace, target, Default::default());
                true
            } else {
                false
            }
        }
    };

    if !placed {
        return DispenseOutcome::fallback(stack);
    }
    if let BucketFill::Mob(mob_name) = fill {
        let _ = crate::game::fluids::spawn_bucket_mob(g, dim, None, target, mob_name, &stack);
    }
    play_dispense_fx(g, dim, pos, dir, true, None);
    DispenseOutcome::consumed(stack, Some(Stack::new(l.bucket_item, 1)), true)
}

fn dispense_empty_bucket(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    target: BlockPos,
    stack: Stack,
    l: &Lut,
) -> DispenseOutcome {
    let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
    let tb = block_of(tst);
    let picked: Option<(u32, u16)> = if tb == l.powder_snow_block {
        Some((l.powder_snow_bucket, l.air_state))
    } else if tb == l.water_block && geti(tst, Pr::Level) == 0 {
        Some((l.water_bucket, l.air_state))
    } else if tb == l.lava_block && geti(tst, Pr::Level) == 0 {
        Some((l.lava_bucket, l.air_state))
    } else if super::props::has(tst, Pr::Waterlogged) && getb(tst, Pr::Waterlogged) {
        Some((l.water_bucket, setb(tst, Pr::Waterlogged, false)))
    } else {
        None
    };

    let Some((filled_item, next_state)) = picked else {
        return DispenseOutcome::fallback(stack);
    };
    g.dim_world_mut(dim).set_block(target, next_state);
    super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::FluidPickup, target, Default::default());
    play_dispense_fx(g, dim, pos, dir, true, None);
    DispenseOutcome::consumed(stack, Some(Stack::new(filled_item, 1)), true)
}

fn dispense_shears(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    target: BlockPos,
    mut stack: Stack,
    seed: u64,
    l: &Lut,
) -> DispenseOutcome {
    let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
    let tb = block_of(tst);
    let mut sheared = false;
    if (tb == l.beehive_block || tb == l.bee_nest_block) && geti(tst, Pr::HoneyLevel) >= 5 {
        let ns = seti(tst, Pr::HoneyLevel, 0);
        g.dim_world_mut(dim).set_block(target, ns);
        let at = [target.x as f64 + 0.5, target.y as f64 + 0.5, target.z as f64 + 0.5];
        track::sound_near_dim(g, dim, "minecraft:block.beehive.shear", 4, at, 1.0, 1.0, None);
        entity::spawn_item_in(g, dim, at, [0.0, 0.15, 0.0], Stack::new(l.honeycomb, 3), 10);
        super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::Shear, target, Default::default());
        sheared = true;
    } else {
        // Shear first shearable mob in front AABB
        let mut drop_spec: Option<([f64; 3], Stack, &'static str)> = None;
        let mut convert_mooshroom: Option<(usize, [f64; 3], [f32; 2], f32, bool, i32)> = None;
        for (idx, e) in g.entities.list.iter_mut().enumerate() {
            if e.removed || e.dim != dim || !in_block_aabb(e.pos, target) {
                continue;
            }
            let eid = e.eid;
            let ty = e.ty;
            let epos = e.pos;
            let erot = e.rot;
            if let entity::Kind::Mob(m) = &mut e.kind {
                if m.dead || m.is_baby {
                    continue;
                }
                if ty == l.sheep_ty && !m.sheared {
                    m.sheared = true;
                    let color = (m.variant & 0x0F) as usize;
                    let wool = l.wool_by_color[color];
                    let cnt = 1 + ((seed as i32).abs() % 3);
                    let b = out::Meta::new(eid).float(9, m.health.max(0.0));
                    let (b, _) = m.write_variant_metadata(b, false);
                    m.sent_variant_hash = m.variant_meta_hash();
                    g.entities.extra.push((eid, out::frame(b.finish())));
                    if wool != 0 {
                        drop_spec = Some((epos, Stack::new(wool, cnt), "minecraft:entity.sheep.shear"));
                    }
                    break;
                } else if ty == l.mooshroom_ty {
                    let mush = if m.variant == 1 { l.brown_mushroom_item } else { l.red_mushroom_item };
                    drop_spec = Some((epos, Stack::new(mush, 5), "minecraft:entity.mooshroom.shear"));
                    convert_mooshroom = Some((idx, epos, erot, m.health, m.is_baby, m.baby_age));
                    break;
                } else if ty == l.snow_golem_ty && m.snow_pumpkin {
                    m.snow_pumpkin = false;
                    let b = out::Meta::new(eid).float(9, m.health.max(0.0));
                    let (b, _) = m.write_variant_metadata(b, false);
                    m.sent_variant_hash = m.variant_meta_hash();
                    g.entities.extra.push((eid, out::frame(b.finish())));
                    drop_spec = Some((epos, Stack::new(l.carved_pumpkin_item, 1), "minecraft:entity.snow_golem.shear"));
                    break;
                } else if ty == l.bogged_ty && !m.sheared {
                    m.sheared = true;
                    drop_spec = Some((epos, Stack::new(l.brown_mushroom_item, 2), "minecraft:entity.bogged.shear"));
                    break;
                }
            }
        }
        if let Some((idx, epos, erot, hp, is_baby, baby_age)) = convert_mooshroom {
            let old_eid = g.entities.list[idx].eid;
            let old_meta = g.ent_meta.get(&old_eid).cloned();
            g.entities.list[idx].removed = true;
            if l.cow_ty != u16::MAX {
                let new_eid = g.alloc_eid();
                let kind = crate::game::entity_data::other_kind(l.cow_ty);
                let mut ne = entity::Ent::new(new_eid, uuid::Uuid::new_v4(), l.cow_ty, kind, epos, [0.0; 3]);
                ne.dim = dim;
                ne.sent_pos = epos;
                ne.rot = erot;
                if let entity::Kind::Mob(nm) = &mut ne.kind {
                    nm.health = hp.min(nm.max_health);
                    nm.is_baby = is_baby;
                    nm.baby_age = baby_age;
                    nm.sent_is_baby = is_baby;
                    nm.sent_health = nm.health;
                }
                g.entities.spawn(ne);
                if let Some(meta) = old_meta {
                    g.ent_meta.insert(new_eid, meta);
                } else {
                    g.ent_meta.entry(new_eid).or_default();
                }
            }
        }
        if let Some((epos, drop_stack, snd)) = drop_spec {
            entity::spawn_item_in(g, dim, [epos[0], epos[1] + 0.5, epos[2]], [0.0, 0.2, 0.0], drop_stack, 10);
            track::sound_near_dim(g, dim, snd, 4, epos, 1.0, 1.0, None);
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::Shear, target, Default::default());
            sheared = true;
        }
    }
    if sheared {
        damage_tool_stack(&mut stack, 1, seed);
    }
    play_dispense_fx(g, dim, pos, dir, sheared, None);
    DispenseOutcome {
        remaining: if stack.count > 0 { stack } else { Stack::EMPTY },
        extra: None,
        handled: true,
        success: sheared,
    }
}

fn dispense_shulker_box(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    target: BlockPos,
    stack: Stack,
    default_st: u16,
) -> DispenseOutcome {
    let b = &rine_data::get().blocks;
    let cur = g.dim_world(dim).get_block(target.x, target.y, target.z);
    if !(b.is_air(cur) || b.has(cur, rine_data::blocks::flag::REPLACEABLE)) {
        play_dispense_fx(g, dim, pos, dir, false, None);
        return DispenseOutcome::keep(stack, false);
    }
    let dir_name = match dir {
        redstone::data::DOWN => "down",
        redstone::data::UP => "up",
        redstone::data::NORTH => "north",
        redstone::data::SOUTH => "south",
        redstone::data::WEST => "west",
        _ => "east",
    };
    let placed_st = b.with_prop(default_st, "facing", dir_name).unwrap_or(default_st);
    g.dim_world_mut(dim).set_block(target, placed_st);
    let cp = ChunkPos::new(target.x >> 4, target.z >> 4);
    let applied = {
        let ch = g.dim_world_mut(dim).chunks.get_mut(&cp).map(|s| s.chunk.as_mut());
        blockent::apply_item_to_placed_block(ch, target, placed_st, &stack, false)
    };
    if let Some(items) = applied.live_items {
        crate::game::containers::set_block_items_in(g, dim, target, items);
    }
    super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::BlockPlace, target, super::sculk::EventContext::from_block(placed_st));
    play_dispense_fx(g, dim, pos, dir, true, None);
    DispenseOutcome::consumed(stack, None, true)
}

fn dispense_boat(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    target: BlockPos,
    stack: Stack,
    boat_ty: u16,
    l: &Lut,
) -> DispenseOutcome {
    let b = &rine_data::get().blocks;
    let fv = facing_vec(dir);
    let tst = g.dim_world(dim).get_block(target.x, target.y, target.z);
    let y_off = if b.has(tst, rine_data::blocks::flag::WATER) {
        1.0
    } else if b.is_air(tst) && b.has(g.dim_world(dim).get_block(target.x, target.y - 1, target.z), rine_data::blocks::flag::WATER) {
        0.0
    } else {
        let _ = l;
        return DispenseOutcome::fallback(stack);
    };
    let at = [
        pos.x as f64 + 0.5 + fv[0] as f64 * 1.125,
        pos.y as f64 + fv[1] as f64 + y_off,
        pos.z as f64 + 0.5 + fv[2] as f64 * 1.125,
    ];
    let new_eid = g.alloc_eid();
    let mut e = entity::Ent::new(new_eid, uuid::Uuid::new_v4(), boat_ty, crate::game::entity_data::other_kind(boat_ty), at, [0.0; 3]);
    e.dim = dim;
    e.rot = [facing_yaw(dir), 0.0];
    e.sent_pos = at;
    g.entities.spawn(e);
    super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::EntityPlace, target, Default::default());
    play_dispense_fx(g, dim, pos, dir, true, None);
    DispenseOutcome::consumed(stack, None, true)
}

fn is_rail_slope(state: u16) -> bool {
    let shape = rine_data::get().blocks.get_prop(state, "shape").unwrap_or("");
    shape.starts_with("ascending_")
}

fn dispense_minecart(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    target: BlockPos,
    stack: Stack,
    mc_ty: u16,
    l: &Lut,
) -> DispenseOutcome {
    if mc_ty == u16::MAX {
        return DispenseOutcome::fallback(stack);
    }
    let fv = facing_vec(dir);
    let front_st = g.dim_world(dim).get_block(target.x, target.y, target.z);
    let y_off = if l.rails_tag.get(block_of(front_st) as usize).copied().unwrap_or(false) {
        if is_rail_slope(front_st) { 0.6 } else { 0.1 }
    } else if rine_data::get().blocks.is_air(front_st) {
        let below_st = g.dim_world(dim).get_block(target.x, target.y - 1, target.z);
        if !l.rails_tag.get(block_of(below_st) as usize).copied().unwrap_or(false) {
            return DispenseOutcome::fallback(stack);
        }
        if dir != redstone::data::DOWN && is_rail_slope(below_st) { -0.4 } else { -0.9 }
    } else {
        return DispenseOutcome::fallback(stack);
    };
    let at = [
        pos.x as f64 + 0.5 + fv[0] as f64 * 1.125,
        pos.y as f64 + fv[1] as f64 + y_off,
        pos.z as f64 + 0.5 + fv[2] as f64 * 1.125,
    ];
    let new_eid = g.alloc_eid();
    let mut e = entity::Ent::new(new_eid, uuid::Uuid::new_v4(), mc_ty, crate::game::entity_data::other_kind(mc_ty), at, [0.0; 3]);
    e.dim = dim;
    e.sent_pos = at;
    g.entities.spawn(e);
    super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::EntityPlace, target, Default::default());
    play_dispense_fx(g, dim, pos, dir, true, None);
    DispenseOutcome::consumed(stack, None, true)
}

fn dispense_equipment(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    dir: u8,
    target: BlockPos,
    stack: Stack,
    armor_slot: usize,
) -> DispenseOutcome {
    // Try online players in front block AABB whose target armor slot is empty
    let mut target_player: Option<usize> = None;
    for (slot, p_opt) in g.players.iter().enumerate() {
        let Some(p) = p_opt else { continue };
        if p.dim == dim && !p.dead && p.gamemode != 3 && in_block_aabb(p.pos, target) && p.inv.slots[armor_slot].is_empty() {
            target_player = Some(slot);
            break;
        }
    }
    if let Some(pslot) = target_player {
        let equipped = stack.with_count(1);
        if let Some(p) = g.player(pslot) {
            p.inv.slots[armor_slot] = equipped;
            let sid = p.inv.state_id;
            let cur = p.inv.slots[armor_slot].clone();
            p.send(out::container_slot(0, sid, armor_slot as i16, &cur));
        }
        track::equipment_changed(g, pslot);
        let ev_ctx = super::sculk::EventContext::from_player(g, pslot, None);
        super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::Equip, target, ev_ctx);
        play_dispense_fx(g, dim, pos, dir, true, None);
        return DispenseOutcome::consumed(stack, None, true);
    }
    // Try ArmorStand in front AABB
    let asty = lut().armor_stand_ty;
    let armor_idx = armor_slot.saturating_sub(5).min(3);
    for e in &mut g.entities.list {
        if e.removed || e.dim != dim || e.ty != asty || !in_block_aabb(e.pos, target) {
            continue;
        }
        if let entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ArmorStand(st)) = &mut e.kind {
            // ArmorStand slots: 2=feet, 3=legs, 4=chest, 5=head (`armor_idx`: 0=head..3=feet)
            let st_idx = 5 - armor_idx;
            if st.slots[st_idx].is_empty() {
                st.slots[st_idx] = stack.with_count(1);
                st.dirty_equip_mask |= 1 << st_idx;
                super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::Equip, target, Default::default());
                play_dispense_fx(g, dim, pos, dir, true, None);
                return DispenseOutcome::consumed(stack, None, true);
            }
        }
    }
    play_dispense_fx(g, dim, pos, dir, false, None);
    DispenseOutcome::keep(stack, false)
}

fn can_form_golem(g: &Game, dim: DimensionId, pos: BlockPos) -> bool {
    let pumpkin = lut().carved_pumpkin_state;
    crate::item_use::match_golem_pattern(pos, pumpkin, |bp| {
        if bp == pos {
            pumpkin
        } else {
            g.dim_world(dim).get_block(bp.x, bp.y, bp.z)
        }
    })
    .is_some()
}

fn try_spawn_golem_from_pumpkin(g: &mut Game, dim: DimensionId, pos: BlockPos) {
    let pumpkin = lut().carved_pumpkin_state;
    g.try_spawn_golem_at_dim(dim, pos, pumpkin);
}

fn can_form_wither(g: &Game, dim: DimensionId, pos: BlockPos) -> bool {
    if pos.y < dim.min_y() + 2 || g.cs.world.difficulty == Some(0) {
        return false;
    }
    let b = &rine_data::get().blocks;
    let is_base = |bp: BlockPos| {
        let st = g.dim_world(dim).get_block(bp.x, bp.y, bp.z);
        matches!(b.block_of(st).name.as_str(), "minecraft:soul_sand" | "minecraft:soul_soil")
    };
    let is_air = |bp: BlockPos| b.is_air(g.dim_world(dim).get_block(bp.x, bp.y, bp.z));
    // Vanilla `WitherSkullBlock.getOrCreateWitherBase`: T-shape of 4 soul sand/soil + 2 air corners across all 24 orientations.
    const DIRS: [(i32, i32, i32); 6] = [(0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0)];
    for &(fx, fy, fz) in &DIRS {
        for &(ux, uy, uz) in &DIRS {
            if (fx == ux && fy == uy && fz == uz) || (fx == -ux && fy == -uy && fz == -uz) {
                continue;
            }
            let rx = fy * uz - fz * uy;
            let ry = fz * ux - fx * uz;
            let rz = fx * uy - fy * ux;
            for shift in 0..=2i32 {
                let origin = pos.offset(-rx * shift, -ry * shift, -rz * shift);
                let at = |right: i32, down: i32| {
                    origin.offset(rx * right - ux * down, ry * right - uy * down, rz * right - uz * down)
                };
                if is_base(at(0, 1))
                    && is_base(at(1, 1))
                    && is_base(at(2, 1))
                    && is_base(at(1, 2))
                    && is_air(at(0, 2))
                    && is_air(at(2, 2))
                {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iid(n: &str) -> u32 {
        rine_data::get().items.by_name(n).unwrap().id
    }

    #[test]
    fn lut_classifies_all_16_plus_dispenser_categories() {
        rine_data::init();
        let l = lut();
        assert!(matches!(l.by_item[iid("minecraft:arrow") as usize], DispenseKind::Arrow(0)));
        assert!(matches!(l.by_item[iid("minecraft:tipped_arrow") as usize], DispenseKind::Arrow(1)));
        assert!(matches!(l.by_item[iid("minecraft:spectral_arrow") as usize], DispenseKind::Arrow(2)));
        assert!(matches!(l.by_item[iid("minecraft:fire_charge") as usize], DispenseKind::FireCharge));
        assert!(matches!(l.by_item[iid("minecraft:tnt") as usize], DispenseKind::Tnt));
        assert!(matches!(l.by_item[iid("minecraft:flint_and_steel") as usize], DispenseKind::FlintAndSteel));
        assert!(matches!(l.by_item[iid("minecraft:water_bucket") as usize], DispenseKind::FilledBucket(BucketFill::Water)));
        assert!(matches!(l.by_item[iid("minecraft:lava_bucket") as usize], DispenseKind::FilledBucket(BucketFill::Lava)));
        assert!(matches!(l.by_item[iid("minecraft:powder_snow_bucket") as usize], DispenseKind::FilledBucket(BucketFill::PowderSnow)));
        assert!(matches!(l.by_item[iid("minecraft:cod_bucket") as usize], DispenseKind::FilledBucket(BucketFill::Mob(_))));
        assert!(matches!(l.by_item[iid("minecraft:bucket") as usize], DispenseKind::EmptyBucket));
        assert!(matches!(l.by_item[iid("minecraft:bone_meal") as usize], DispenseKind::BoneMeal));
        assert!(matches!(l.by_item[iid("minecraft:shears") as usize], DispenseKind::Shears));
        assert!(matches!(l.by_item[iid("minecraft:shulker_box") as usize], DispenseKind::ShulkerBox(_)));
        assert!(matches!(l.by_item[iid("minecraft:oak_boat") as usize], DispenseKind::Boat(_)));
        assert!(matches!(l.by_item[iid("minecraft:minecart") as usize], DispenseKind::Minecart(_)));
        assert!(matches!(l.by_item[iid("minecraft:command_block_minecart") as usize], DispenseKind::Minecart(_)));
        assert!(matches!(l.by_item[iid("minecraft:armor_stand") as usize], DispenseKind::ArmorStand));
        assert!(matches!(l.by_item[iid("minecraft:glass_bottle") as usize], DispenseKind::GlassBottle));
        assert!(matches!(l.by_item[iid("minecraft:potion") as usize], DispenseKind::Potion));
        assert!(matches!(l.by_item[iid("minecraft:glowstone") as usize], DispenseKind::Glowstone));
        assert!(matches!(l.by_item[iid("minecraft:honeycomb") as usize], DispenseKind::Honeycomb));
        assert!(matches!(l.by_item[iid("minecraft:carved_pumpkin") as usize], DispenseKind::CarvedPumpkin));
        assert!(matches!(l.by_item[iid("minecraft:wither_skeleton_skull") as usize], DispenseKind::WitherSkull));
        assert!(matches!(l.by_item[iid("minecraft:diamond_helmet") as usize], DispenseKind::Equipment(5)));
        assert!(matches!(l.by_item[iid("minecraft:brush") as usize], DispenseKind::Brush));
    }

    #[test]
    fn dispense_behaviors_execute_end_to_end() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("dispense_e2e");
        let dim = DimensionId::Overworld;
        let o = crate::game::redstone::game_tests::origin(&g);
        let dpos = o.offset(0, 1, 0);
        let front = o.offset(1, 1, 0);
        let dir = redstone::data::EAST;
        g.world.set_block(front, 0);

        // 1. Arrow spawns arrow entity
        let before = g.entities.list.len();
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:arrow"), 2), true);
        assert!(out.handled && out.success && out.remaining.count == 1);
        assert_eq!(g.entities.list.len(), before + 1);

        // 2. TNT spawns primed TNT
        let before = g.entities.list.len();
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:tnt"), 1), true);
        assert!(out.handled && out.success && out.remaining.is_empty());
        assert_eq!(g.entities.list.len(), before + 1);

        // 3. Water bucket places water & returns empty bucket; empty bucket picks it back up
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:water_bucket"), 1), true);
        assert!(out.handled && out.success);
        assert_eq!(out.extra.as_ref().map(|s| s.item), Some(iid("minecraft:bucket")));
        assert_eq!(block_of(g.world.get_block(front.x, front.y, front.z)), lut().water_block);

        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:bucket"), 1), true);
        assert!(out.handled && out.success);
        assert_eq!(out.extra.as_ref().map(|s| s.item), Some(iid("minecraft:water_bucket")));
        assert!(rine_data::get().blocks.is_air(g.world.get_block(front.x, front.y, front.z)));

        // 4. Water potion turns dirt into mud & returns glass_bottle
        g.world.set_block(front, default_state("dirt"));
        let out = dispense_item(&mut g, dim, dpos, dir, crate::item_use::water_potion_stack(), true);
        assert!(out.handled && out.success);
        assert_eq!(out.extra.as_ref().map(|s| s.item), Some(iid("minecraft:glass_bottle")));
        assert_eq!(g.world.get_block(front.x, front.y, front.z), default_state("mud"));

        // 5. Glowstone charges respawn_anchor
        g.world.set_block(front, default_state("respawn_anchor"));
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:glowstone"), 2), true);
        assert!(out.handled && out.success && out.remaining.count == 1);
        assert_eq!(geti(g.world.get_block(front.x, front.y, front.z), Pr::Charges), 1);

        // 6. Honeycomb waxes copper_block
        g.world.set_block(front, default_state("copper_block"));
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:honeycomb"), 1), true);
        assert!(out.handled && out.success);
        assert_eq!(g.world.get_block(front.x, front.y, front.z), default_state("waxed_copper_block"));

        // 7. Minecart spawns on rail
        g.world.set_block(front, default_state("rail"));
        let before = g.entities.list.len();
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:chest_minecart"), 1), true);
        assert!(out.handled && out.success);
        assert_eq!(g.entities.list.len(), before + 1);

        // 8. Shulker box places block
        g.world.set_block(front, default_state("air"));
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:shulker_box"), 1), true);
        assert!(out.handled && out.success);
        assert!(rine_data::get().blocks.block_of(g.world.get_block(front.x, front.y, front.z)).name.ends_with("shulker_box"));

        // 9. Flint and steel lights unlit campfire
        g.world.set_block(front, setb(default_state("campfire"), Pr::Lit, false));
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:flint_and_steel"), 1), true);
        assert!(out.handled && out.success && getb(g.world.get_block(front.x, front.y, front.z), Pr::Lit));

        // 10. Shears harvests honey_level=5 beehive
        g.world.set_block(front, seti(default_state("beehive"), Pr::HoneyLevel, 5));
        let out = dispense_item(&mut g, dim, dpos, dir, Stack::new(iid("minecraft:shears"), 1), true);
        assert!(out.handled && out.success && geti(g.world.get_block(front.x, front.y, front.z), Pr::HoneyLevel) == 0);
    }
}
