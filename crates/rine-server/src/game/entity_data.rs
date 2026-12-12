//! What every entity shares: the base NBT of `Entity.saveWithoutId` /
//! `Entity.load`, the base synched data (`Entity.defineSynchedData`), and
//! vanilla per-type defaults for the types Rine does not simulate yet.
//!
//! Per-type defaults come from the vanilla 26.3 server itself
//! (`tools/entity_defaults.py`: `/summon <type> <pos> {}` then `/data get`).
//! Saving an entity writes the live base fields, then the type's own fields,
//! then fields set by NBT that Rine keeps as data, then the remaining vanilla
//! defaults, so `/data get` and saved files carry the same keys and values a
//! vanilla server would write for an entity in that state.

use super::cmd::EntMeta;
use super::entity::{Ent, Entities, Kind};
use crate::stack::Stack;
use ahash::{AHashMap, AHashSet};
use bytes::Bytes;
use rine_protocol::nbt::{uuid_from_tag, uuid_tag, Tag};
use rine_world::ChunkPos;
use std::sync::OnceLock;

/// Type ids Rine refers to by name, resolved once.
pub struct Ids {
    pub item: u16,
    pub tnt: u16,
    pub falling_block: u16,
    pub player: u16,
    pub arrow: u16,
    pub experience_orb: u16,
    pub snowball: u16,
    pub egg: u16,
    pub ender_pearl: u16,
    pub chicken: u16,
    pub endermite: u16,
    pub blaze: u16,
}

pub fn ids() -> &'static Ids {
    static IDS: OnceLock<Ids> = OnceLock::new();
    IDS.get_or_init(|| {
        let t = &rine_data::get().entities;
        let id = |n: &str| t.id(n).map_or(0, |v| v as u16);
        Ids {
            item: id("item"),
            tnt: id("tnt"),
            falling_block: id("falling_block"),
            player: id("player"),
            arrow: id("arrow"),
            experience_orb: id("experience_orb"),
            snowball: id("snowball"),
            egg: id("egg"),
            ender_pearl: id("ender_pearl"),
            chicken: id("chicken"),
            endermite: id("endermite"),
            blaze: id("blaze"),
        }
    })
}

/// Keys `Entity.load` reads itself (plus `id` and `Passengers`, which belong
/// to `EntityType.loadEntityRecursive`). Anything else is type data.
const BASE: &[&str] = &[
    "Pos", "Motion", "Rotation", "fall_distance", "Fire", "Air", "OnGround", "Invulnerable", "invulnerable_time", "PortalCooldown", "UUID",
    "CustomName", "CustomNameVisible", "Silent", "NoGravity", "Glowing", "TicksFrozen", "HasVisualFire", "data", "Tags", "Team", "id",
    "Passengers",
];

struct TypeDefaults {
    tag: Tag,
    living: bool,
    gravity: bool,
}

fn defaults_table() -> &'static [Option<TypeDefaults>] {
    static T: OnceLock<Vec<Option<TypeDefaults>>> = OnceLock::new();
    T.get_or_init(|| {
        let types = &rine_data::get().entities;
        types
            .defaults_snbt
            .iter()
            .enumerate()
            .map(|(id, snbt)| {
                let mut tag = rine_command::args::snbt::parse_str((*snbt)?).ok()?;
                if let Tag::Compound(c) = &mut tag {
                    // base fields always come from the live entity
                    c.retain(|(k, _)| !BASE.contains(&k.as_str()));
                }
                let name = types.list[id].name.as_str();
                // LivingEntity saves `attributes`; it is the one marker every living type has.
                let living = tag.get("attributes").is_some();
                Some(TypeDefaults { tag, living, gravity: !NO_GRAVITY_TRAVEL.contains(&name) })
            })
            .collect()
    })
}

/// Living types whose own `travel` does not apply gravity: flying movers
/// (`travelFlying`), no-physics bodies, and the attached shulker.
const NO_GRAVITY_TRAVEL: &[&str] = &["ender_dragon", "wither", "ghast", "happy_ghast", "phantom", "vex", "shulker"];

/// The vanilla NBT of a fresh entity of this type, without the live keys.
pub fn defaults(ty: u16) -> Option<&'static Tag> {
    defaults_table().get(ty as usize)?.as_ref().map(|d| &d.tag)
}

/// `Kind` for every vanilla 26.3 entity type (all 90 mobs, 29 vehicles, 21 projectiles, 16 utilities/decorations).
pub fn other_kind(ty: u16) -> Kind {
    use super::entity::{ai, ArrowKind, HurtingProjKind, SpecialProjKind, ThrowableKind};
    let name = rine_data::get().entities.list.get(ty as usize).map_or("", |t| t.name.as_str());
    match name {
        "arrow" => return Kind::Arrow { kind: ArrowKind::Normal, owner_eid: 0, damage: 2.0, in_ground: false, in_ground_time: 0, pickup: 1, crit: false },
        "spectral_arrow" => return Kind::Arrow { kind: ArrowKind::Spectral, owner_eid: 0, damage: 2.0, in_ground: false, in_ground_time: 0, pickup: 1, crit: false },
        "trident" => return Kind::Arrow { kind: ArrowKind::Trident, owner_eid: 0, damage: 8.0, in_ground: false, in_ground_time: 0, pickup: 1, crit: false },
        "experience_orb" => return Kind::XpOrb { value: 1, count: 1 },
        "snowball" => return Kind::Throwable { kind: ThrowableKind::Snowball, owner_eid: 0 },
        "egg" => return Kind::Throwable { kind: ThrowableKind::Egg, owner_eid: 0 },
        "ender_pearl" => return Kind::Throwable { kind: ThrowableKind::EnderPearl, owner_eid: 0 },
        "experience_bottle" => return Kind::Throwable { kind: ThrowableKind::ExperienceBottle, owner_eid: 0 },
        "splash_potion" => return Kind::Throwable { kind: ThrowableKind::SplashPotion(crate::potion::PotionRef::default()), owner_eid: 0 },
        "lingering_potion" => return Kind::Throwable { kind: ThrowableKind::LingeringPotion(crate::potion::PotionRef::default()), owner_eid: 0 },
        "llama_spit" => return Kind::Throwable { kind: ThrowableKind::LlamaSpit, owner_eid: 0 },
        "area_effect_cloud" => return Kind::AreaEffectCloud(Box::default()),
        "small_fireball" => return Kind::HurtingProj { kind: HurtingProjKind::SmallFireball, owner_eid: 0 },
        "fireball" => return Kind::HurtingProj { kind: HurtingProjKind::LargeFireball { power: 1 }, owner_eid: 0 },
        "dragon_fireball" => return Kind::HurtingProj { kind: HurtingProjKind::DragonFireball, owner_eid: 0 },
        "wither_skull" => return Kind::HurtingProj { kind: HurtingProjKind::WitherSkull { dangerous: false }, owner_eid: 0 },
        "wind_charge" => return Kind::HurtingProj { kind: HurtingProjKind::WindCharge, owner_eid: 0 },
        "breeze_wind_charge" => return Kind::HurtingProj { kind: HurtingProjKind::BreezeWindCharge, owner_eid: 0 },
        "shulker_bullet" => return Kind::SpecialProj { kind: SpecialProjKind::ShulkerBullet { target_player: None, target_mob: None }, owner_eid: 0 },
        "evoker_fangs" => return Kind::SpecialProj { kind: SpecialProjKind::EvokerFangs { warmup: 0, life: 22, sent_event: false }, owner_eid: 0 },
        "firework_rocket" => {
            return Kind::SpecialProj {
                kind: SpecialProjKind::FireworkRocket {
                    lifetime: 20,
                    shot_at_angle: false,
                    attached_player: None,
                    attached_eid: None,
                    explosions: 0,
                },
                owner_eid: 0,
            };
        }
        "eye_of_ender" => return Kind::SpecialProj { kind: SpecialProjKind::EyeOfEnder { target_x: 0, target_z: 0, survive_after_death: true }, owner_eid: 0 },
        "fishing_bobber" => return Kind::SpecialProj { kind: SpecialProjKind::FishingBobber(super::projectile::FishingBobberState::default()), owner_eid: 0 },
        _ => {}
    }
    if let Some(vc) = ai::vehicle::classify_vehicle(name) {
        return match vc {
            ai::vehicle::VehicleClass::Boat(b) => Kind::Boat(b),
            ai::vehicle::VehicleClass::Minecart(mc) => Kind::Minecart(mc),
        };
    }
    if let Some(uk) = ai::misc_ent::classify_utility(name) {
        return Kind::Utility(uk);
    }
    if ai::mobs::profile(ty).is_mob {
        return Kind::Mob(Box::new(ai::MobState::new(ty)));
    }
    let living = defaults_table().get(ty as usize).and_then(|d| d.as_ref()).is_some_and(|d| d.living);
    Kind::Other { living }
}

/// `Block.getFriction` by block id: 0.6 except the slippery blocks.
fn friction_of(block: u16) -> f32 {
    static T: OnceLock<Vec<f32>> = OnceLock::new();
    let t = T.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let mut v = vec![0.6f32; b.blocks.len()];
        for (name, f) in [("ice", 0.98), ("packed_ice", 0.98), ("frosted_ice", 0.98), ("blue_ice", 0.989), ("slime_block", 0.8)] {
            if let Some(info) = b.block(name) {
                v[info.id as usize] = f;
            }
        }
        v
    });
    t.get(block as usize).copied().unwrap_or(0.6)
}

/// `LivingEntity.aiStep` + `travelInAir`/`travelInFluid` for non-AI entities:
/// applies fluid currents/buoyancy, tiny speed snap, collision move, gravity, and drag.
pub fn travel_no_ai(w: &super::world::World, e: &mut Ent) {
    for v in &mut e.vel {
        if v.abs() < 0.003 { *v = 0.0; }
    }
    let gravity = !e.no_gravity && defaults_table().get(e.ty as usize).and_then(|d| d.as_ref()).is_some_and(|d| d.gravity);
    let (ew, eh) = e.size();
    let mut cache = super::entity::ai::path_type::ChunkBlockCache::new(w);
    let fluid = super::entity::ai::fluid::sample_entity_fluids(&mut cache, e.pos, ew, eh, eh * 0.85, gravity);
    let in_fluid = fluid.in_water() || fluid.in_lava();
    if in_fluid {
        fluid.apply_currents(&mut e.vel, false);
    }
    let block_friction = if e.on_ground && !in_fluid {
        let st = w.get_block(e.pos[0].floor() as i32, (e.pos[1] - 0.500001).floor() as i32, e.pos[2].floor() as i32);
        friction_of(rine_data::get().blocks.state(st).block)
    } else {
        1.0
    };
    super::entity::move_ent(w, e);
    if fluid.in_water() {
        e.vel = [e.vel[0] * 0.8, (if gravity { e.vel[1] - 0.02 } else { e.vel[1] }) * 0.8, e.vel[2] * 0.8];
    } else if fluid.in_lava() {
        e.vel = [e.vel[0] * 0.5, (if gravity { e.vel[1] - 0.02 } else { e.vel[1] }) * 0.5, e.vel[2] * 0.5];
    } else {
        let f = (block_friction * 0.91) as f64;
        let vy = if gravity { e.vel[1] - 0.08 } else { e.vel[1] };
        e.vel = [e.vel[0] * f, vy * 0.98f32 as f64, e.vel[2] * f];
    }
    if !in_fluid && e.on_ground && e.vel[0] == 0.0 && e.vel[2] == 0.0 {
        e.asleep = true;
    }
}

/// `BlockState.CODEC`: the block id for a default state, else
/// `{id, properties}` with every property of the state.
pub fn block_state_tag(state: u16) -> Tag {
    let b = &rine_data::get().blocks;
    let info = b.block_of(state);
    let id = if info.name.contains(':') { info.name.clone() } else { format!("minecraft:{}", info.name) };
    if state as u32 == info.default_state || info.props.is_empty() {
        return Tag::String(id);
    }
    let rel = state as u32 - info.min_state;
    let props = info
        .props
        .iter()
        .map(|p| {
            let i = (rel / p.stride.max(1)) as usize % p.values.len().max(1);
            (p.name.clone(), Tag::String(p.values.get(i).cloned().unwrap_or_default()))
        })
        .collect();
    Tag::compound().with("id", Tag::String(id)).with("properties", Tag::Compound(props))
}

/// `BlockState.CODEC` decode: a block id, or `{id, properties}` where missing
/// or unknown properties keep their default value.
pub fn block_state_from_tag(t: &Tag) -> Option<u16> {
    let b = &rine_data::get().blocks;
    let (id, props) = match t {
        Tag::String(s) => (s.as_str(), None),
        Tag::Compound(_) => (t.get_str("id")?, t.get_compound("properties")),
        _ => return None,
    };
    let info = b.block(id.strip_prefix("minecraft:").unwrap_or(id))?;
    let mut state = info.default_state;
    if let Some(props) = props {
        for (k, v) in props.entries() {
            let Some(p) = info.props.iter().find(|p| p.name == *k) else { continue };
            let Some(want) = v.as_str().and_then(|v| p.values.iter().position(|x| x == v)) else { continue };
            let cur = ((state - info.min_state) / p.stride.max(1)) as usize % p.values.len().max(1);
            state = state - cur as u32 * p.stride + want as u32 * p.stride;
        }
    }
    Some(state as u16)
}

fn put(c: &mut Vec<(String, Tag)>, k: &str, v: Tag) {
    c.push((k.to_string(), v));
}

static DEFAULT_META: OnceLock<EntMeta> = OnceLock::new();

/// Live fields of `Entity.saveWithoutId` that are not in `EntMeta`.
pub struct BaseLive {
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    /// `[yRot, xRot]`
    pub rot: [f32; 2],
    pub fall_distance: f64,
    pub on_ground: bool,
    pub uuid: uuid::Uuid,
    pub no_gravity: bool,
}

/// The base part of `Entity.saveWithoutId`, shared by players and other
/// entities, in vanilla write order.
pub fn save_base(c: &mut Vec<(String, Tag)>, b: &BaseLive, meta: Option<&EntMeta>) {
    let m = meta.unwrap_or_else(|| DEFAULT_META.get_or_init(EntMeta::default));
    put(c, "Pos", Tag::doubles(&b.pos));
    put(c, "Motion", Tag::doubles(&b.vel));
    put(c, "Rotation", Tag::floats(&b.rot));
    put(c, "fall_distance", Tag::Double(b.fall_distance));
    put(c, "Fire", Tag::Short(m.fire));
    put(c, "Air", Tag::Short(m.air));
    put(c, "OnGround", Tag::bool(b.on_ground));
    put(c, "Invulnerable", Tag::bool(m.invulnerable));
    put(c, "PortalCooldown", Tag::Int(m.portal_cooldown));
    if m.invulnerable_time > 0 {
        put(c, "invulnerable_time", Tag::Int(m.invulnerable_time));
    }
    put(c, "UUID", uuid_tag(b.uuid));
    if let Some(name) = &m.custom_name {
        put(c, "CustomName", name.to_nbt());
    }
    if m.custom_name_visible {
        put(c, "CustomNameVisible", Tag::bool(true));
    }
    if m.silent {
        put(c, "Silent", Tag::bool(true));
    }
    if b.no_gravity {
        put(c, "NoGravity", Tag::bool(true));
    }
    if m.glowing {
        put(c, "Glowing", Tag::bool(true));
    }
    if m.ticks_frozen > 0 {
        put(c, "TicksFrozen", Tag::Int(m.ticks_frozen));
    }
    if m.visual_fire {
        put(c, "HasVisualFire", Tag::bool(true));
    }
    if !m.tags.is_empty() {
        put(c, "Tags", Tag::List(m.tags.iter().map(|t| Tag::String(t.clone())).collect()));
    }
    if let Some(d) = m.data.as_ref().filter(|d| !d.entries().is_empty()) {
        put(c, "data", d.clone());
    }
}

/// `Entity.saveWithoutId` for a non-player entity.
pub fn save(e: &Ent, meta: Option<&EntMeta>) -> Tag {
    let m = meta.unwrap_or_else(|| DEFAULT_META.get_or_init(EntMeta::default));
    let mut c: Vec<(String, Tag)> = Vec::with_capacity(40);
    let fall_distance = match &e.kind {
        Kind::Mob(mob) => mob.fall_distance,
        _ => m.fall_distance,
    };
    let live = BaseLive { pos: e.pos, vel: e.vel, rot: e.rot, fall_distance, on_ground: e.on_ground, uuid: e.uuid, no_gravity: e.no_gravity };
    save_base(&mut c, &live, Some(m));
    if let Kind::Mob(mob) = &e.kind {
        // Sync live Fire / Air / TicksFrozen in place (never emit duplicate TicksFrozen).
        let mut had_frozen = false;
        for (k, v) in &mut c {
            if k == "Fire" { *v = Tag::Short(mob.fire_ticks); }
            else if k == "Air" { *v = Tag::Short(mob.air_supply); }
            else if k == "TicksFrozen" { *v = Tag::Int(mob.ticks_frozen); had_frozen = true; }
        }
        if !had_frozen && mob.ticks_frozen > 0 {
            put(&mut c, "TicksFrozen", Tag::Int(mob.ticks_frozen));
        }
    }
    let types = &rine_data::get().entities;
    // addAdditionalSaveData of the simulated types
    match &e.kind {
        Kind::Item { stack, pickup_delay, health } => {
            put(&mut c, "Health", Tag::Short(*health));
            put(&mut c, "Age", Tag::Short(e.age as i16));
            put(&mut c, "PickupDelay", Tag::Short(*pickup_delay as i16));
            put(&mut c, "Item", stack.to_nbt());
        }
        Kind::Tnt { fuse } => put(&mut c, "fuse", Tag::Short(*fuse as i16)),
        Kind::Falling { state } => {
            put(&mut c, "BlockState", block_state_tag(*state));
            put(&mut c, "Time", Tag::Int(e.age));
        }
        Kind::Mob(mob) => {
            let prof = super::entity::ai::mobs::profile(e.ty);
            put(&mut c, "Health", Tag::Float(mob.health));
            put(&mut c, "HurtTime", Tag::Short(mob.hurt_time as i16));
            put(&mut c, "DeathTime", Tag::Short(mob.death_time as i16));
            put(&mut c, "PersistenceRequired", Tag::bool(mob.persistence_required));
            put(&mut c, "LeftHanded", Tag::bool(mob.left_handed));
            if mob.no_ai { put(&mut c, "NoAI", Tag::bool(true)); }
            if prof.uses_age_nbt {
                let age = if mob.is_baby { mob.baby_age } else { mob.breed_cooldown.max(0) };
                put(&mut c, "Age", Tag::Int(age));
            } else if types.knows_key(e.ty as u32, "IsBaby") {
                put(&mut c, "IsBaby", Tag::bool(mob.is_baby));
            }
            if mob.in_love > 0 { put(&mut c, "InLove", Tag::Int(mob.in_love)); }
            super::entity::ai::behaviors::nbt::save_active_effects(mob.active_effects.as_deref(), &mut c);
            super::entity::ai::behaviors::nbt::save_behavior_nbt(&mob.behavior, &mut c);
            if prof.archetype == super::entity::ai::mobs::MobArchetype::Creeper {
                put(&mut c, "powered", Tag::bool(mob.powered));
                put(&mut c, "Fuse", Tag::Short(mob.max_swell as i16));
                put(&mut c, "ExplosionRadius", Tag::Byte(mob.explosion_radius as i8));
                put(&mut c, "ignited", Tag::bool(mob.ignited));
            }
            if prof.archetype == super::entity::ai::mobs::MobArchetype::Slime {
                put(&mut c, "Size", Tag::Int(i32::from(mob.slime_size.saturating_sub(1))));
            }
            if prof.archetype == super::entity::ai::mobs::MobArchetype::Sheep {
                put(&mut c, "Sheared", Tag::bool(mob.sheared));
                put(&mut c, "Color", Tag::Byte((mob.variant & 0x0F) as i8));
            }
            if prof.archetype == super::entity::ai::mobs::MobArchetype::WitherBoss {
                put(&mut c, "Invul", Tag::Int(mob.wither_invuln()));
            }
            if mob.tamed {
                put(&mut c, "Sitting", Tag::bool(mob.sitting));
                if let Some(u) = mob.owner_uuid {
                    let bytes = u.as_u128();
                    put(&mut c, "Owner", Tag::IntArray(vec![
                        (bytes >> 96) as i32,
                        (bytes >> 64) as i32,
                        (bytes >> 32) as i32,
                        bytes as i32,
                    ]));
                }
            }
            let ename = types.list.get(e.ty as usize).map_or("", |t| t.name.as_str());
            let (vt, svt) = crate::components::variants::variant_nbt_for_save(ename, mob.variant, mob.sound_variant);
            if let Some((k, v)) = vt {
                put(&mut c, k, v);
            }
            if let Some((k, v)) = svt {
                put(&mut c, k, v);
            }
            match ename {
                "wolf" | "cat" => put(&mut c, "CollarColor", Tag::Byte(mob.collar_color as i8)),
                "snow_golem" => put(&mut c, "Pumpkin", Tag::bool(mob.snow_pumpkin)),
                "pufferfish" => {
                    put(&mut c, "PuffState", Tag::Int(i32::from(mob.puff_state)));
                    if mob.behavior.is_from_bucket() { put(&mut c, "FromBucket", Tag::bool(true)); }
                }
                "axolotl" | "cod" | "salmon" | "tropical_fish" | "tadpole" => {
                    if mob.behavior.is_from_bucket() { put(&mut c, "FromBucket", Tag::bool(true)); }
                }
                "endermite" => put(&mut c, "Lifetime", Tag::Int(mob.no_action_time)),
                "bee" => put(&mut c, "HasNectar", Tag::bool((mob.bee_flags & super::entity::ai::behaviors::passive::BEE_FLAG_HAS_NECTAR) != 0)),
                "turtle" => put(&mut c, "HasEgg", Tag::bool(mob.behavior.turtle_has_egg())),
                "villager" => {
                    if let Some(m) = mob.merchant.as_deref() {
                        put(
                            &mut c,
                            "VillagerData",
                            Tag::compound()
                                .with("type", Tag::String(crate::trading::villager_type_name(m.data.vtype).to_string()))
                                .with("profession", Tag::String(crate::trading::profession_name(m.data.prof).to_string()))
                                .with("level", Tag::Int(m.data.level)),
                        );
                        put(&mut c, "VillagerDataFinalized", Tag::bool(m.data_finalized));
                        put(&mut c, "Xp", Tag::Int(m.villager_xp));
                        put(&mut c, "FoodLevel", Tag::Byte(m.food_level));
                        put(&mut c, "LastRestock", Tag::Long(m.last_restock_time));
                        put(&mut c, "LastGossipDecay", Tag::Long(m.last_gossip_decay));
                        put(&mut c, "RestocksToday", Tag::Int(m.restocks_today));
                        if !m.gossips.is_empty() {
                            put(&mut c, "Gossips", m.gossips.to_nbt());
                        }
                        if let Some(offers) = &m.offers {
                            let recipes: Vec<Tag> = offers.iter().map(crate::trading::MerchantOffer::to_nbt).collect();
                            put(&mut c, "Offers", Tag::compound().with("Recipes", Tag::List(recipes)));
                        }
                    }
                }
                "wandering_trader" => {
                    if let Some(m) = mob.merchant.as_deref() {
                        put(&mut c, "DespawnDelay", Tag::Int(m.despawn_delay));
                        if let Some(offers) = &m.offers {
                            let recipes: Vec<Tag> = offers.iter().map(crate::trading::MerchantOffer::to_nbt).collect();
                            put(&mut c, "Offers", Tag::compound().with("Recipes", Tag::List(recipes)));
                        }
                    }
                }
                _ => {}
            }
            if let Some(eq) = mob.equip.as_deref() {
                if eq.can_pick_up_loot {
                    put(&mut c, "CanPickUpLoot", Tag::bool(true));
                }
                let (eq_tag, dc_tag) = super::entity::ai::equip::equip_to_nbt(eq);
                if let Some(et) = eq_tag {
                    put(&mut c, "equipment", et);
                }
                if let Some(dt) = dc_tag {
                    put(&mut c, "drop_chances", dt);
                }
            }
        }
        Kind::Arrow { kind, damage, in_ground, in_ground_time, pickup, crit, .. } => {
            put(&mut c, "damage", Tag::Double(f64::from(*damage)));
            put(&mut c, "inGround", Tag::bool(*in_ground));
            put(&mut c, "life", Tag::Short(*in_ground_time as i16));
            put(&mut c, "pickup", Tag::Byte(*pickup as i8));
            put(&mut c, "crit", Tag::bool(*crit));
            super::entity::ai::behaviors::nbt::save_arrow_extra(e.eid, *kind, &mut c);
        }
        Kind::XpOrb { value, count } => {
            put(&mut c, "Age", Tag::Short(e.age as i16));
            put(&mut c, "Health", Tag::Short(5));
            put(&mut c, "Value", Tag::Int(*value));
            put(&mut c, "Count", Tag::Int(*count as i32));
        }
        Kind::Minecart(mc) => {
            mc.save_nbt(&mut c);
            let slots = match mc.kind {
                super::entity::ai::vehicle::MinecartKind::Chest => 27,
                super::entity::ai::vehicle::MinecartKind::Hopper => 5,
                _ => 0,
            };
            if slots > 0 {
                let items = super::containers::entity_store_items(e.eid, slots);
                if let Some(it) = super::entity::ai::behaviors::nbt::encode_items_nbt(&items) { put(&mut c, "Items", it); }
            }
        }
        Kind::Boat(b) if b.has_chest => {
            let items = super::containers::entity_store_items(e.eid, 27);
            if let Some(it) = super::entity::ai::behaviors::nbt::encode_items_nbt(&items) { put(&mut c, "Items", it); }
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::LeashKnot(bp)) => {
            put(&mut c, "block_pos", Tag::IntArray(bp.to_vec()));
        }
        Kind::AreaEffectCloud(cloud) => cloud.save_nbt(&mut c, e.age),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => f.save_nbt(&mut c),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) => p.save_nbt(&mut c),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) => stand.save_nbt(&mut c),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::EndCrystal { show_bottom, beam_target }) => {
            if let Some(bp) = beam_target { put(&mut c, "beam_target", Tag::IntArray(vec![bp.x, bp.y, bp.z])); }
            put(&mut c, "ShowBottom", Tag::Byte(i8::from(*show_bottom)));
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Interaction(i)) => i.save_nbt(&mut c),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Cushion(cs)) => cs.save_nbt(&mut c),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::OminousItemSpawner { state, .. }) => state.save_nbt(&mut c),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Display(d)) => d.save_nbt(&mut c),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Mannequin(m)) => m.save_nbt(&mut c),
        Kind::HurtingProj { kind: super::projectile::HurtingProjKind::WitherSkull { dangerous }, .. } => put(&mut c, "dangerous", Tag::bool(*dangerous)),
        Kind::HurtingProj { kind: super::projectile::HurtingProjKind::LargeFireball { power }, .. } => put(&mut c, "ExplosionPower", Tag::Byte(*power as i8)),
        Kind::SpecialProj { kind: super::projectile::SpecialProjKind::FireworkRocket { lifetime, shot_at_angle, .. }, .. } => {
            put(&mut c, "Life", Tag::Int(e.age));
            put(&mut c, "LifeTime", Tag::Int(i32::from(*lifetime)));
            put(&mut c, "ShotAtAngle", Tag::bool(*shot_at_angle));
        }
        Kind::SpecialProj { kind: super::projectile::SpecialProjKind::EvokerFangs { warmup, .. }, .. } => put(&mut c, "Warmup", Tag::Int(i32::from(*warmup))),
        Kind::Throwable { kind, .. } if !m.extra.as_ref().is_some_and(|x| x.get("Item").is_some()) => {
            use super::projectile::ThrowableKind as Tk;
            let item_name = match kind {
                Tk::Snowball => Some("snowball"), Tk::Egg => Some("egg"), Tk::EnderPearl => Some("ender_pearl"),
                Tk::ExperienceBottle => Some("experience_bottle"), Tk::SplashPotion(_) => Some("splash_potion"),
                Tk::LingeringPotion(_) => Some("lingering_potion"), Tk::LlamaSpit => None,
            };
            if let Some(info) = item_name.and_then(|n| rine_data::get().items.by_name(n)) {
                put(&mut c, "Item", Stack::new(info.id, 1).to_nbt());
            }
        }
        Kind::Throwable { .. } | Kind::HurtingProj { .. } | Kind::SpecialProj { .. } | Kind::Boat(_) | Kind::Utility(_) | Kind::Other { .. } => {}
    }
    if matches!(e.kind, Kind::Arrow { .. } | Kind::Throwable { .. } | Kind::HurtingProj { .. } | Kind::SpecialProj { .. }) {
        if !m.extra.as_ref().is_some_and(|x| x.get("HasBeenShot").is_some()) { put(&mut c, "HasBeenShot", Tag::bool(e.age > 0)); }
        if e.age > 2 && !m.extra.as_ref().is_some_and(|x| x.get("LeftOwner").is_some()) { put(&mut c, "LeftOwner", Tag::bool(true)); }
    }
    let mut out = Tag::Compound(c);
    for (k, v) in m.extra.iter().flat_map(Tag::entries) {
        if out.get(k).is_none() {
            out.put(k, v.clone());
        }
    }
    for (k, v) in defaults(e.ty).iter().flat_map(|d| d.entries()) {
        if out.get(k).is_none() {
            out.put(k, v.clone());
        }
    }
    out
}

/// Bring an NBT value to the type the vanilla default has, the way the typed
/// getters of `ValueInput` do: numbers convert, other mismatches are dropped
/// (vanilla falls back to the default value).
fn coerce(v: &Tag, like: Option<&Tag>) -> Option<Tag> {
    let Some(like) = like else { return Some(v.clone()) };
    if like.id() == v.id() {
        return Some(v.clone());
    }
    Some(match like {
        Tag::Byte(_) => Tag::Byte(v.as_byte()?),
        Tag::Short(_) => Tag::Short(v.as_short()?),
        Tag::Int(_) => Tag::Int(v.as_int()?),
        Tag::Long(_) => Tag::Long(v.as_long()?),
        Tag::Float(_) => Tag::Float(v.as_float()?),
        Tag::Double(_) => Tag::Double(v.as_double()?),
        _ => return None,
    })
}

/// `Entity.load` (and the `readAdditionalSaveData` of the simulated types)
/// into an entity and its side data. The UUID is the caller's business:
/// `/summon` checks it for duplicates, `/data` keeps the old one.
pub fn load(e: &mut Ent, m: &mut EntMeta, t: &Tag) {
    let pos = t.get_doubles::<3>("Pos").unwrap_or([0.0; 3]);
    e.pos = [pos[0].clamp(-3.0000512E7, 3.0000512E7), pos[1].clamp(-2.0E7, 2.0E7), pos[2].clamp(-3.0000512E7, 3.0000512E7)];
    let vel = t.get_doubles::<3>("Motion").unwrap_or([0.0; 3]);
    e.vel = vel.map(|v| if v.abs() > 10.0 { 0.0 } else { v });
    e.rot = t.get_floats::<2>("Rotation").unwrap_or([0.0; 2]);
    m.fall_distance = t.get_double_or("fall_distance", 0.0);
    m.fire = t.get_short_or("Fire", 0);
    m.air = t.get_int_or("Air", 300) as i16;
    e.on_ground = t.get_bool_or("OnGround", false);
    m.invulnerable = t.get_bool_or("Invulnerable", false);
    m.invulnerable_time = t.get_int_or("invulnerable_time", 0);
    m.portal_cooldown = t.get_int_or("PortalCooldown", 0);
    m.custom_name = t.get("CustomName").map(super::cmd::select::text_from_tag);
    m.custom_name_visible = t.get_bool_or("CustomNameVisible", false);
    m.silent = t.get_bool_or("Silent", false);
    e.no_gravity = t.get_bool_or("NoGravity", false);
    m.glowing = t.get_bool_or("Glowing", false);
    m.ticks_frozen = t.get_int_or("TicksFrozen", 0);
    if let Kind::Mob(mob) = &mut e.kind {
        mob.ticks_frozen = m.ticks_frozen.clamp(0, 140);
    }
    m.visual_fire = t.get_bool_or("HasVisualFire", false);
    m.data = t.get_compound("data").filter(|d| !d.entries().is_empty()).cloned();
    m.tags.clear();
    for s in t.get_list("Tags").iter().filter_map(Tag::as_str) {
        if m.tags.len() < 1024 && !m.tags.iter().any(|x| x == s) {
            m.tags.push(s.to_string());
        }
    }

    // readAdditionalSaveData: the fields Rine simulates for its own types
    let types = &rine_data::get().entities;
    let ty_id = e.ty;
    let mut own: &[&str] = &[];
    match &mut e.kind {
        Kind::Item { stack, pickup_delay, health } => {
            own = &["Health", "Age", "PickupDelay", "Item"];
            *health = t.get_short_or("Health", 5);
            e.age = t.get_short_or("Age", 0) as i32;
            *pickup_delay = t.get_short_or("PickupDelay", 0) as i32;
            // an item without a valid stack is discarded
            *stack = t.get("Item").and_then(Stack::from_nbt).unwrap_or(Stack::EMPTY);
            if stack.is_empty() {
                e.removed = true;
            }
        }
        Kind::Tnt { fuse } => {
            own = &["fuse"];
            *fuse = t.get_short_or("fuse", 80) as i32;
        }
        Kind::Falling { state } => {
            own = &["BlockState", "Time"];
            *state = t.get("BlockState").and_then(block_state_from_tag).unwrap_or_else(|| rine_data::get().blocks.default_state("sand"));
            e.age = t.get_int_or("Time", 0);
        }
        Kind::Mob(mob) => {
            own = &[
                "Health", "HurtTime", "DeathTime", "TicksFrozen", "NoAI", "PersistenceRequired", "LeftHanded",
                "Age", "IsBaby", "powered", "Fuse", "ExplosionRadius", "ignited", "Size", "Sheared", "Color",
                "CollarColor", "Sitting", "Owner", "Pumpkin", "PuffState", "FromBucket", "Lifetime", "HasNectar",
                "HasEgg", "HomePos", "RabbitType", "Variant", "CanPickUpLoot", "equipment", "drop_chances",
                "VillagerData", "VillagerDataFinalized", "Xp", "FoodLevel", "LastRestock", "LastGossipDecay",
                "RestocksToday", "Gossips", "Offers", "DespawnDelay",
            ];
            let prof = super::entity::ai::mobs::profile(ty_id);
            mob.health = t.get("Health").and_then(Tag::as_float).unwrap_or(prof.max_health);
            mob.hurt_time = t.get_short_or("HurtTime", 0) as i32;
            mob.death_time = t.get_short_or("DeathTime", 0) as i32;
            mob.ticks_frozen = t.get_int_or("TicksFrozen", 0).max(0);
            mob.dead = mob.health <= 0.0;
            mob.no_ai = t.get_bool_or("NoAI", false);
            mob.persistence_required = t.get_bool_or("PersistenceRequired", false);
            mob.left_handed = t.get_bool_or("LeftHanded", false);
            if prof.uses_age_nbt {
                let age = t.get_int_or("Age", 0);
                if age < 0 { mob.baby_age = age; mob.is_baby = true; } else { mob.breed_cooldown = age; mob.is_baby = false; }
            } else if types.knows_key(ty_id as u32, "IsBaby") {
                mob.is_baby = t.get_bool_or("IsBaby", false);
            }
            mob.in_love = t.get_int_or("InLove", 0).max(0);
            mob.active_effects = super::entity::ai::behaviors::nbt::load_active_effects(t);
            super::entity::ai::behaviors::nbt::load_behavior_nbt(&mut mob.behavior, t);
            mob.sent_is_baby = mob.is_baby;
            if prof.archetype == super::entity::ai::mobs::MobArchetype::Creeper {
                mob.powered = t.get_bool_or("powered", false);
                mob.max_swell = t.get_short_or("Fuse", 30).max(1) as i32;
                mob.explosion_radius = t.get("ExplosionRadius").and_then(Tag::as_byte).unwrap_or(3).max(0) as u8;
                mob.ignited = t.get_bool_or("ignited", false);
            }
            if prof.archetype == super::entity::ai::mobs::MobArchetype::Slime {
                if let Some(sz) = t.get("Size").and_then(Tag::as_int) {
                    mob.set_slime_size((sz + 1).clamp(1, 127) as u8);
                }
            }
            if prof.archetype == super::entity::ai::mobs::MobArchetype::Sheep {
                mob.sheared = t.get_bool_or("Sheared", false);
                mob.variant = i32::from(t.get("Color").and_then(Tag::as_byte).unwrap_or(0) & 0x0F);
            }
            if prof.archetype == super::entity::ai::mobs::MobArchetype::WitherBoss {
                if let Some(w) = mob.wither.as_deref_mut() {
                    w.invuln = t.get_int_or("Invul", 0).max(0);
                    w.sent_invuln = w.invuln;
                }
            }
            mob.sitting = t.get_bool_or("Sitting", false);
            if let Some(u) = t.get_uuid("Owner") {
                mob.owner_uuid = Some(u);
                mob.tamed = true;
            }
            let ename = types.list.get(ty_id as usize).map_or("", |x| x.name.as_str());
            let (vid, svid) = crate::components::variants::resolve_entity_variant_from_nbt(ename, t);
            if let Some(v) = vid {
                mob.variant = v;
            }
            if let Some(sv) = svid {
                mob.sound_variant = sv;
            }
            match ename {
                "wolf" | "cat" => {
                    mob.collar_color = (t.get("CollarColor").and_then(Tag::as_byte).unwrap_or(14) as u8).min(15);
                }
                "snow_golem" => mob.snow_pumpkin = t.get_bool_or("Pumpkin", true),
                "pufferfish" => {
                    mob.puff_state = t.get_int_or("PuffState", 0).clamp(0, 2) as u8;
                    if t.get_bool_or("FromBucket", false) { mob.behavior.set_from_bucket(true); }
                }
                "axolotl" | "cod" | "salmon" | "tropical_fish" | "tadpole" => {
                    if t.get_bool_or("FromBucket", false) { mob.behavior.set_from_bucket(true); }
                }
                "endermite" => mob.no_action_time = t.get_int_or("Lifetime", 0).max(0),
                "bee" => {
                    if t.get_bool_or("HasNectar", false) {
                        mob.bee_flags |= super::entity::ai::behaviors::passive::BEE_FLAG_HAS_NECTAR;
                    }
                }
                "turtle" => {
                    mob.behavior.set_turtle_has_egg(t.get_bool_or("HasEgg", false));
                    if let Some(Tag::IntArray(a)) = t.get("HomePos") {
                        if a.len() >= 3 { mob.behavior.set_turtle_home_pos([a[0], a[1], a[2]]); }
                    }
                }
                "villager" => {
                    if let Some(m) = mob.merchant.as_deref_mut() {
                        if let Some(vd) = t.get("VillagerData") {
                            if let Some(vt) = vd.get_str("type").and_then(crate::trading::villager_type_id) {
                                m.data.vtype = vt;
                            }
                            if let Some(pr) = vd.get_str("profession").and_then(crate::trading::profession_id) {
                                m.data.prof = pr;
                            }
                            m.data.level = vd.get_int_or("level", 1).clamp(1, 5);
                        }
                        if let Some(v) = vid {
                            if let Ok(vt) = u8::try_from(v) {
                                m.data.vtype = vt;
                            }
                        }
                        m.data_finalized = t.get_bool_or("VillagerDataFinalized", false);
                        m.villager_xp = t.get_int_or("Xp", 0).max(0);
                        m.food_level = t.get("FoodLevel").and_then(Tag::as_byte).unwrap_or(0);
                        m.last_restock_time = t.get("LastRestock").and_then(Tag::as_long).unwrap_or(0);
                        m.last_gossip_decay = t.get("LastGossipDecay").and_then(Tag::as_long).unwrap_or(0);
                        m.restocks_today = t.get_int_or("RestocksToday", 0).max(0);
                        if let Some(gs) = t.get("Gossips") {
                            m.gossips = crate::trading::GossipContainer::from_nbt(gs);
                        }
                        if let Some(Tag::List(recipes)) = t.get("Offers").and_then(|o| o.get("Recipes")) {
                            m.offers = Some(recipes.iter().filter_map(crate::trading::MerchantOffer::from_nbt).collect());
                        }
                        mob.variant = m.data.vtype as i32;
                    }
                }
                "wandering_trader" => {
                    if let Some(m) = mob.merchant.as_deref_mut() {
                        m.despawn_delay = t.get_int_or("DespawnDelay", 0);
                        if let Some(Tag::List(recipes)) = t.get("Offers").and_then(|o| o.get("Recipes")) {
                            m.offers = Some(recipes.iter().filter_map(crate::trading::MerchantOffer::from_nbt).collect());
                        }
                    }
                }
                _ => {}
            }
            mob.equip = super::entity::ai::equip::equip_from_nbt(t);
            mob.sent_variant_hash = mob.variant_meta_hash();
            mob.fire_ticks = m.fire;
            mob.air_supply = m.air;
            mob.fall_distance = m.fall_distance;
            mob.y_head_rot = e.rot[0];
            mob.y_body_rot = e.rot[0];
            mob.sent_rot = e.rot;
            mob.sent_head_rot = e.rot[0];
            mob.sent_health = mob.health;
        }
        Kind::Arrow { kind, damage, in_ground, in_ground_time, pickup, crit, .. } => {
            own = &["damage", "inGround", "life", "pickup", "crit", "item", "PierceLevel", "Loyalty", "Owner"];
            *damage = t.get("damage").and_then(Tag::as_double).unwrap_or(2.0) as f32;
            *in_ground = t.get_bool_or("inGround", false);
            *in_ground_time = t.get_short_or("life", 0).max(0) as u16;
            *pickup = t.get("pickup").and_then(Tag::as_byte).unwrap_or(0).clamp(0, 2) as u8;
            *crit = t.get_bool_or("crit", false);
            super::entity::ai::behaviors::nbt::load_arrow_extra(e.eid, kind, t);
        }
        Kind::XpOrb { value, count } => {
            own = &["Age", "Health", "Value", "Count"];
            e.age = t.get_short_or("Age", 0) as i32;
            *value = t.get_int_or("Value", 1).max(0);
            *count = t.get_int_or("Count", 1).clamp(1, u16::MAX as i32) as u16;
        }
        Kind::Minecart(mc) => {
            own = &["DisplayOffset", "PushX", "PushZ", "Fuel", "fuse", "explosion_power", "explosion_speed_factor", "Enabled", "Items"];
            mc.load_nbt(t);
            let slots = match mc.kind { super::entity::ai::vehicle::MinecartKind::Chest => 27, super::entity::ai::vehicle::MinecartKind::Hopper => 5, _ => 0 };
            if slots > 0 { if let Some(items) = super::entity::ai::behaviors::nbt::decode_items_nbt(slots, t) { super::containers::set_entity_store_items(e.eid, items); } }
        }
        Kind::Boat(b) if b.has_chest => {
            own = &["Items"];
            if let Some(items) = super::entity::ai::behaviors::nbt::decode_items_nbt(27, t) { super::containers::set_entity_store_items(e.eid, items); }
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::LeashKnot(bp)) => {
            own = &["block_pos"];
            if let Some(Tag::IntArray(a)) = t.get("block_pos") { if a.len() >= 3 { *bp = [a[0], a[1], a[2]]; } }
        }
        Kind::AreaEffectCloud(cloud) => {
            own = &["Age", "Duration", "WaitTime", "ReapplicationDelay", "DurationOnUse", "RadiusOnUse", "RadiusPerTick", "Radius", "Owner", "custom_particle", "potion_contents", "potion_duration_scale"];
            cloud.load_nbt(t, &mut e.age);
        }
        Kind::Throwable { kind, .. } => {
            if let Some(st) = t.get("Item").and_then(Stack::from_nbt) {
                if matches!(kind, super::projectile::ThrowableKind::SplashPotion(_) | super::projectile::ThrowableKind::LingeringPotion(_)) {
                    let (contents, scale) = st.potion_contents();
                    let (pr, _custom) = crate::potion::PotionRef::from_contents(&contents, scale);
                    match kind {
                        super::projectile::ThrowableKind::SplashPotion(r) => *r = pr,
                        super::projectile::ThrowableKind::LingeringPotion(r) => *r = pr,
                        _ => {}
                    }
                }
                e.spawn_meta = Some(crate::out::frame(crate::out::Meta::new(e.eid).item(8, &st).finish()));
            }
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => {
            own = &["block_pos", "Item", "ItemRotation", "ItemDropChance", "Facing", "Invisible", "Fixed"];
            let (new_pos, new_rot) = f.load_nbt(t, e.pos);
            e.pos = new_pos;
            e.rot = new_rot;
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) => {
            own = &["facing", "block_pos", "variant"];
            let (new_pos, new_rot) = p.load_nbt(t, e.pos);
            e.pos = new_pos;
            e.rot = new_rot;
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) => {
            own = &["Invisible", "Small", "ShowArms", "DisabledSlots", "NoBasePlate", "Marker", "Pose", "equipment"];
            stand.load_nbt(t);
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::EndCrystal { show_bottom, beam_target }) => {
            own = &["beam_target", "ShowBottom"];
            *show_bottom = t.get("ShowBottom").and_then(Tag::as_int).map_or(true, |v| v != 0);
            *beam_target = t.get("beam_target").and_then(|v| match v {
                Tag::IntArray(a) if a.len() >= 3 => Some(rine_protocol::BlockPos::new(a[0], a[1], a[2])),
                _ => None,
            });
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Display(d)) => { own = super::entity::ai::behaviors::nbt::DISPLAY_OWN_KEYS; d.load_nbt(t); }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Interaction(i)) => { own = super::entity::ai::behaviors::nbt::INTERACTION_OWN_KEYS; i.load_nbt(t); }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Mannequin(m)) => { own = super::entity::ai::behaviors::nbt::MANNEQUIN_OWN_KEYS; m.load_nbt(t); }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Cushion(cs)) => { own = super::entity::ai::behaviors::nbt::CUSHION_OWN_KEYS; cs.load_nbt(t); }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::OminousItemSpawner { state, .. }) => { own = super::entity::ai::behaviors::nbt::OMINOUS_OWN_KEYS; state.load_nbt(t); }
        Kind::HurtingProj { kind: super::projectile::HurtingProjKind::WitherSkull { dangerous }, .. } => {
            own = &["dangerous"];
            *dangerous = t.get_bool_or("dangerous", false);
        }
        Kind::HurtingProj { kind: super::projectile::HurtingProjKind::LargeFireball { power }, .. } => {
            own = &["ExplosionPower"];
            *power = t.get("ExplosionPower").and_then(Tag::as_byte).unwrap_or(1).clamp(0, 127) as u8;
        }
        Kind::SpecialProj { kind: super::projectile::SpecialProjKind::FireworkRocket { lifetime, shot_at_angle, .. }, .. } => {
            own = &["Life", "LifeTime", "ShotAtAngle"];
            e.age = t.get_int_or("Life", 0).max(0);
            *lifetime = t.get_int_or("LifeTime", 20).clamp(1, i16::MAX as i32) as i16;
            *shot_at_angle = t.get_bool_or("ShotAtAngle", false);
        }
        Kind::SpecialProj { kind: super::projectile::SpecialProjKind::EvokerFangs { warmup, .. }, .. } => {
            own = &["Warmup"];
            *warmup = t.get_int_or("Warmup", 0).clamp(0, i16::MAX as i32) as i16;
        }
        Kind::HurtingProj { .. }
        | Kind::SpecialProj { .. }
        | Kind::Boat(_)
        | Kind::Utility(_)
        | Kind::Other { .. } => {}
    }

    // Keys the type does not know are dropped, as vanilla drops them.
    let def = defaults(e.ty);
    let mut extra: Vec<(String, Tag)> = Vec::new();
    let is_mob = matches!(e.kind, Kind::Mob(_));
    for (k, v) in t.entries() {
        if BASE.contains(&k.as_str())
            || own.contains(&k.as_str())
            || (is_mob && super::entity::ai::behaviors::nbt::MOB_BEHAVIOR_OWN_KEYS.contains(&k.as_str()))
        {
            continue;
        }
        let like = def.and_then(|d| d.get(k));
        if like.is_none() && !types.knows_key(e.ty as u32, k) {
            continue;
        }
        if let Some(v) = coerce(v, like) {
            extra.push((k.clone(), v));
        }
    }
    m.extra = (!extra.is_empty()).then_some(Tag::Compound(extra));
    e.spawn_data = spawn_data(e.ty, &e.kind, m.extra.as_ref());
    e.spawn_meta = meta_frame(e, m);
    e.asleep = false;
}

/// `data` of `ClientboundAddEntityPacket` from `getAddEntityPacket`: the 3D
/// direction for item frames (`Facing`) and paintings (`facing`, 2D).
fn spawn_data(ty: u16, kind: &Kind, extra: Option<&Tag>) -> i32 {
    if let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = kind {
        return i32::from(f.facing());
    }
    if let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) = kind {
        return i32::from(p.facing());
    }
    let name = rine_data::get().entities.list[ty as usize].name.as_str();
    let get = |k: &str| extra.and_then(|t| t.get(k)).and_then(Tag::as_int);
    match name {
        // Direction.from2DDataValue: south, west, north, east -> 3, 4, 2, 5
        "painting" => [3, 4, 2, 5][get("facing").unwrap_or(0).rem_euclid(4) as usize],
        _ => 0,
    }
}

/// Base synched data that differs from the defaults (`Entity.defineSynchedData`):
/// 0 shared flags (invisible, glowing), 1 air, 2 custom name, 3 name visible, 4 silent,
/// 5 no gravity, 7 ticks frozen. Encoded once; `None` when all are default.
pub fn meta_frame(e: &Ent, m: &EntMeta) -> Option<Bytes> {
    let invisible = matches!(
        &e.kind,
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) if f.is_invisible()
    ) || matches!(
        &e.kind,
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(s)) if s.is_invisible()
    );
    let default = !m.glowing && !invisible && m.air == 300 && m.custom_name.is_none() && !m.custom_name_visible && !m.silent && !e.no_gravity && m.ticks_frozen == 0;
    if default {
        return None;
    }
    let mut b = crate::out::Meta::new(e.eid);
    let flags = (if m.glowing { 0x40 } else { 0 }) | (if invisible { 0x20 } else { 0 });
    if flags != 0 {
        b = b.byte(0, flags);
    }
    if m.air != 300 {
        b = b.varint(1, i32::from(m.air));
    }
    if m.custom_name.is_some() {
        b = b.opt_text(2, m.custom_name.as_ref());
    }
    if m.custom_name_visible {
        b = b.boolean(3, true);
    }
    if m.silent {
        b = b.boolean(4, true);
    }
    if e.no_gravity {
        b = b.boolean(5, true);
    }
    if m.ticks_frozen > 0 {
        b = b.varint(7, m.ticks_frozen);
    }
    Some(crate::out::frame(b.finish()))
}

/// Translation key of the type's name (`EntityType.getDescriptionId`).
pub fn name_key(ty: u16) -> &'static str {
    &keys().get(ty as usize).map_or("", |k| k.1.as_str())
}

/// Registry key of the type (`minecraft:zombie`).
pub fn type_key(ty: u16) -> &'static str {
    &keys().get(ty as usize).map_or("minecraft:marker", |k| k.0.as_str())
}

fn keys() -> &'static [(String, String)] {
    static K: OnceLock<Vec<(String, String)>> = OnceLock::new();
    K.get_or_init(|| {
        rine_data::get().entities.list.iter().map(|t| (format!("minecraft:{}", t.name), format!("entity.minecraft.{}", t.name))).collect()
    })
}

/// Vanilla `Entity.save`: `saveWithoutId` plus `"id": "minecraft:<type>"`.
pub fn save_with_id(e: &Ent, meta: Option<&EntMeta>) -> Tag {
    let mut tag = save(e, meta);
    tag.put("id", Tag::String(type_key(e.ty).to_string()));
    tag
}

/// Recursive `Entity.save` including nested `"Passengers"` compounds (`Entity.saveAsPassenger`).
pub fn save_with_passengers(
    ents: &Entities,
    ent_meta: &AHashMap<i32, EntMeta>,
    e: &Ent,
    depth: u8,
) -> Tag {
    let mut tag = save_with_id(e, ent_meta.get(&e.eid));
    if depth < 16 {
        if let Some(plist) = ents.passengers.get(&e.eid) {
            let mut children = Vec::new();
            for &peid in plist {
                if let Some(child) = ents.get(peid) {
                    if !child.removed && child.info().save {
                        children.push(save_with_passengers(ents, ent_meta, child, depth + 1));
                    }
                }
            }
            if !children.is_empty() {
                tag.put("Passengers", Tag::List(children));
            }
        }
    }
    tag
}

fn spawn_entity_recursive(
    ents: &mut Entities,
    next_eid: &mut i32,
    ent_meta: &mut AHashMap<i32, EntMeta>,
    live_uuids: &mut AHashSet<uuid::Uuid>,
    dim: rine_world::DimensionId,
    tag: &Tag,
    depth: u8,
) -> Option<i32> {
    if let Some(u) = tag.get("UUID").and_then(uuid_from_tag) {
        if !live_uuids.insert(u) {
            return None;
        }
    }
    let (mut e, meta) = decode_saved_entity(tag, next_eid)?;
    e.dim = dim;
    let eid = e.eid;
    live_uuids.insert(e.uuid);
    ents.spawn(e);
    ent_meta.insert(eid, meta);
    if depth < 16 {
        for ptag in tag.get_list("Passengers") {
            if let Some(child_eid) = spawn_entity_recursive(ents, next_eid, ent_meta, live_uuids, dim, ptag, depth + 1) {
                if let Some(ci) = ents.slot_of(child_eid) {
                    ents.list[ci].vehicle_eid = eid;
                }
                ents.passengers.entry(eid).or_default().push(child_eid);
            }
        }
    }
    Some(eid)
}

fn collect_passenger_eids_recursive(ents: &Entities, root_eid: i32, out: &mut Vec<i32>, depth: u8) {
    if depth >= 16 {
        return;
    }
    if let Some(plist) = ents.passengers.get(&root_eid) {
        for &peid in plist {
            out.push(peid);
            collect_passenger_eids_recursive(ents, peid, out, depth + 1);
        }
    }
}

/// Decodes one entity compound from an Anvil `entities/*.mca` chunk (`EntityType.loadEntityRecursive`).
pub fn decode_saved_entity(tag: &Tag, next_eid: &mut i32) -> Option<(Ent, EntMeta)> {
    let id_str = tag.get_str("id")?;
    let short = id_str.strip_prefix("minecraft:").unwrap_or(id_str);
    let types = &rine_data::get().entities;
    let ty_u32 = types.id(short)?;
    if !types.list[ty_u32 as usize].save {
        return None;
    }
    let ty = ty_u32 as u16;
    let uuid = tag.get("UUID").and_then(uuid_from_tag).unwrap_or_else(uuid::Uuid::new_v4);
    let eid = *next_eid;
    *next_eid += 1;
    let i = ids();
    let kind = if ty == i.item {
        Kind::Item { stack: Stack::EMPTY, pickup_delay: 0, health: 5 }
    } else if ty == i.tnt {
        Kind::Tnt { fuse: 80 }
    } else if ty == i.falling_block {
        Kind::Falling { state: 0 }
    } else {
        other_kind(ty)
    };
    let mut e = Ent::new(eid, uuid, ty, kind, [0.0; 3], [0.0; 3]);
    let mut meta = EntMeta::default();
    load(&mut e, &mut meta, tag);
    if e.removed {
        return None;
    }
    e.sent_pos = e.pos;
    e.sent_vel = e.vel;
    Some((e, meta))
}

/// Vanilla 26.3 `EntityStorage.storeEntities` chunk root NBT (`DataVersion`, `Position`, `Entities`).
pub fn encode_entity_chunk_nbt(pos: ChunkPos, entities: Vec<Tag>) -> Tag {
    Tag::compound()
        .with("DataVersion", Tag::Int(rine_world::anvil::DATA_VERSION_26_3))
        .with("Position", Tag::IntArray(vec![pos.x, pos.z]))
        .with("Entities", Tag::List(entities))
}

/// Extracts the `"Entities"` list from an Anvil entity chunk compound,
/// upgrading pre-26.3 entity chunks via `DataFixers::upgrade_entity_chunk_nbt`.
pub fn decode_entity_chunk_nbt(tag: &Tag) -> Vec<Tag> {
    if rine_world::saved::datafix::DataFixers::needs_upgrade(rine_world::saved::datafix::DataFixers::data_version(tag)) {
        let mut upgraded = tag.clone();
        rine_world::saved::datafix::DataFixers::upgrade_entity_chunk_nbt(&mut upgraded);
        return upgraded.get_list("Entities").to_vec();
    }
    tag.get_list("Entities").to_vec()
}

/// Spawns decoded entities from newly loaded Anvil entity chunks, deduplicating by UUID.
pub fn spawn_loaded_entities(
    ents: &mut Entities,
    next_eid: &mut i32,
    ent_meta: &mut AHashMap<i32, EntMeta>,
    loaded: Vec<(ChunkPos, Vec<Tag>)>,
) {
    spawn_loaded_entities_in(ents, next_eid, ent_meta, rine_world::DimensionId::Overworld, loaded);
}

/// Dimension-aware variant of `spawn_loaded_entities`.
pub fn spawn_loaded_entities_in(
    ents: &mut Entities,
    next_eid: &mut i32,
    ent_meta: &mut AHashMap<i32, EntMeta>,
    dim: rine_world::DimensionId,
    loaded: Vec<(ChunkPos, Vec<Tag>)>,
) {
    if loaded.is_empty() {
        return;
    }
    let mut live_uuids: AHashSet<uuid::Uuid> = ents.list.iter().filter(|e| !e.removed).map(|e| e.uuid).collect();
    for (_cp, tags) in loaded {
        for tag in &tags {
            let _ = spawn_entity_recursive(ents, next_eid, ent_meta, &mut live_uuids, dim, tag, 0);
        }
    }
}

/// Snapshots all live saveable entities grouped by chunk for `chunks` in Overworld.
pub fn snapshot_chunk_entities(
    ents: &Entities,
    ent_meta: &AHashMap<i32, EntMeta>,
    chunks: impl IntoIterator<Item = ChunkPos>,
) -> Vec<(ChunkPos, Vec<Tag>)> {
    snapshot_chunk_entities_in(ents, ent_meta, rine_world::DimensionId::Overworld, chunks)
}

/// Dimension-aware variant of `snapshot_chunk_entities`.
pub fn snapshot_chunk_entities_in(
    ents: &Entities,
    ent_meta: &AHashMap<i32, EntMeta>,
    dim: rine_world::DimensionId,
    chunks: impl IntoIterator<Item = ChunkPos>,
) -> Vec<(ChunkPos, Vec<Tag>)> {
    let mut by_chunk: AHashMap<ChunkPos, Vec<Tag>> = chunks.into_iter().map(|cp| (cp, Vec::new())).collect();
    if by_chunk.is_empty() {
        return Vec::new();
    }
    for e in &ents.list {
        if e.removed || e.dim != dim || !e.info().save || e.vehicle_eid != 0 {
            continue;
        }
        let cp = e.chunk();
        if let Some(bucket) = by_chunk.get_mut(&cp) {
            bucket.push(save_with_passengers(ents, ent_meta, e, 0));
        }
    }
    by_chunk.into_iter().collect()
}

/// Serializes and marks removed all entities inside `unloaded` chunks in Overworld.
pub fn unload_chunk_entities(
    ents: &mut Entities,
    ent_meta: &AHashMap<i32, EntMeta>,
    unloaded: &[ChunkPos],
) -> Vec<(ChunkPos, Vec<Tag>)> {
    unload_chunk_entities_in(ents, ent_meta, rine_world::DimensionId::Overworld, unloaded)
}

/// Dimension-aware variant of `unload_chunk_entities`.
pub fn unload_chunk_entities_in(
    ents: &mut Entities,
    ent_meta: &AHashMap<i32, EntMeta>,
    dim: rine_world::DimensionId,
    unloaded: &[ChunkPos],
) -> Vec<(ChunkPos, Vec<Tag>)> {
    if unloaded.is_empty() {
        return Vec::new();
    }
    let mut by_chunk: AHashMap<ChunkPos, Vec<Tag>> = unloaded.iter().copied().map(|cp| (cp, Vec::new())).collect();
    let mut to_remove: Vec<i32> = Vec::new();
    for e in &ents.list {
        if e.removed || e.dim != dim || e.vehicle_eid != 0 {
            continue;
        }
        let cp = e.chunk();
        if let Some(bucket) = by_chunk.get_mut(&cp) {
            if e.info().save {
                bucket.push(save_with_passengers(ents, ent_meta, e, 0));
            }
            to_remove.push(e.eid);
            collect_passenger_eids_recursive(ents, e.eid, &mut to_remove, 0);
        }
    }
    for eid in to_remove {
        if let Some(idx) = ents.slot_of(eid) {
            ents.list[idx].removed = true;
        }
        ents.passengers.remove(&eid);
    }
    by_chunk.into_iter().collect()
}

/// Precomputed `item_id -> Option<entity_type_id>` for all `*_spawn_egg` items.
fn spawn_egg_lut() -> &'static [Option<u16>] {
    static LUT: OnceLock<Vec<Option<u16>>> = OnceLock::new();
    LUT.get_or_init(|| {
        let d = rine_data::get();
        d.items
            .items
            .iter()
            .map(|it| {
                let short = it.name.strip_prefix("minecraft:").unwrap_or(&it.name);
                let mob = short.strip_suffix("_spawn_egg")?;
                d.entities.id(mob).map(|id| id as u16)
            })
            .collect()
    })
}

/// True when `item` is a vanilla `SpawnEggItem`.
#[inline]
pub fn is_spawn_egg(item: u32) -> bool {
    spawn_egg_lut().get(item as usize).copied().flatten().is_some()
}

/// `SpawnEggItem.getType(itemStack)`: `minecraft:entity_data.id` overrides the
/// egg's default entity type.
pub fn spawn_egg_entity_type(stack: &Stack) -> Option<u16> {
    if !is_spawn_egg(stack.item) {
        return None;
    }
    let c = crate::components::ids();
    if let Some(ed) = stack.component_nbt(c.entity_data) {
        if let Some(id) = ed.get_str("id") {
            let short = id.strip_prefix("minecraft:").unwrap_or(id);
            if let Some(eid) = rine_data::get().entities.id(short) {
                return Some(eid as u16);
            }
        }
    }
    spawn_egg_lut().get(stack.item as usize).copied().flatten()
}

/// Spawns an entity from a spawn egg into `entities` / `ent_meta`, applying
/// `minecraft:entity_data`, `minecraft:custom_name`, and optional baby flags.
#[allow(clippy::too_many_arguments)]
pub fn spawn_from_egg(
    entities: &mut Entities,
    ent_meta: &mut AHashMap<i32, EntMeta>,
    eid: i32,
    tick: u64,
    peaceful: bool,
    ty: u16,
    pos: [f64; 3],
    stack: &Stack,
    is_op: bool,
    baby: bool,
) -> Option<i32> {
    spawn_from_egg_with_inhabited_in(entities, ent_meta, eid, tick, 0, peaceful, rine_world::DimensionId::Overworld, ty, pos, stack, is_op, baby)
}

/// Dimension-aware variant of [`spawn_from_egg`] that forwards the chunk's `inhabited_time` to `DifficultyInstance`.
#[allow(clippy::too_many_arguments)]
pub fn spawn_from_egg_with_inhabited_in(
    entities: &mut Entities,
    ent_meta: &mut AHashMap<i32, EntMeta>,
    eid: i32,
    tick: u64,
    inhabited_time: i64,
    peaceful: bool,
    dim: rine_world::DimensionId,
    ty: u16,
    pos: [f64; 3],
    stack: &Stack,
    is_op: bool,
    baby: bool,
) -> Option<i32> {
    let info = rine_data::get().entities.get(ty as u32)?;
    if !info.peaceful && peaceful {
        return None;
    }
    let kind = other_kind(ty);
    let seed = tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
    let yaw = (super::entity::rand_f64(seed) as f32) * 360.0 - 180.0;
    let mut e = Ent::new(eid, uuid::Uuid::new_v4(), ty, kind, pos, [0.0; 3]);
    e.dim = dim;
    e.rot = [yaw, 0.0];
    let mut meta = EntMeta::default();

    let c = crate::components::ids();
    let mut load_tag = Tag::compound();
    let mut has_tag = false;

    let op_only = matches!(info.name.as_str(), "command_block_minecart" | "spawner_minecart" | "marker");
    if !op_only || is_op {
        if let Some(Tag::Compound(fields)) = stack.component_nbt(c.entity_data) {
            for (k, v) in fields {
                if matches!(k.as_str(), "id" | "Pos" | "UUID") {
                    continue;
                }
                super::blockent::put(&mut load_tag, k, v.clone());
                has_tag = true;
            }
        }
    }
    if stack.apply_mob_components_to_nbt(info.name.as_str(), &mut load_tag) {
        has_tag = true;
    }
    if let Some(cn) = stack.component_nbt(c.custom_name) {
        super::blockent::put(&mut load_tag, "CustomName", cn.clone());
        has_tag = true;
    }
    let prof = super::entity::ai::mobs::profile(ty);
    if baby {
        // Exact vanilla `SpawnEggItem.spawnOffspringFromSpawnEgg`: only mobs that can be babies spawn offspring.
        if prof.baby_meta_idx == 0 {
            return None;
        }
        if prof.uses_age_nbt {
            super::blockent::put(&mut load_tag, "Age", Tag::Int(-24000));
        } else {
            super::blockent::put(&mut load_tag, "IsBaby", Tag::Byte(1));
        }
        has_tag = true;
    }
    let has_rot = load_tag.get("Rotation").is_some();
    if has_tag {
        load(&mut e, &mut meta, &load_tag);
    } else if let Kind::Mob(m) = &mut e.kind {
        let diff = super::entity::ai::finalize::DifficultyInstance::new(2, tick as i64, inhabited_time);
        let _ = super::entity::ai::finalize::finalize_mob_spawn(m, 0, diff, false, 0);
    }
    e.pos = pos;
    if !baby && !has_rot {
        e.rot = [yaw, 0.0];
    }
    e.sent_pos = pos;
    e.sent_vel = e.vel;
    if let Kind::Mob(m) = &mut e.kind {
        m.y_head_rot = e.rot[0];
        m.y_body_rot = e.rot[0];
        m.sent_rot = e.rot;
        m.sent_head_rot = e.rot[0];
    }
    entities.spawn(e);
    ent_meta.insert(eid, meta);
    Some(eid)
}

/// Spawns a player-thrown projectile with custom pitch offset, speed, and optional item metadata.
#[allow(clippy::too_many_arguments)]
pub fn spawn_throwable_with(
    entities: &mut Entities,
    next_eid: &mut i32,
    kind: super::projectile::ThrowableKind,
    owner_eid: i32,
    eye: [f64; 3],
    yaw_deg: f32,
    pitch_deg: f32,
    roll: f32,
    speed: f32,
    owner_vel: [f64; 3],
    owner_on_ground: bool,
    item_meta: Option<&Stack>,
    seed: u64,
) -> i32 {
    let vel = super::projectile::shoot_from_rotation(yaw_deg, pitch_deg, roll, speed, 1.0, owner_vel, owner_on_ground, seed);
    let pos = [eye[0], eye[1] - 0.1, eye[2]];
    let ents = &rine_data::get().entities;
    let ids = ids();
    let ty = match kind {
        super::projectile::ThrowableKind::Snowball => ids.snowball,
        super::projectile::ThrowableKind::Egg => ids.egg,
        super::projectile::ThrowableKind::EnderPearl => ids.ender_pearl,
        super::projectile::ThrowableKind::ExperienceBottle => ents.id("experience_bottle").map_or(ids.snowball, |v| v as u16),
        super::projectile::ThrowableKind::SplashPotion(_) => ents.id("splash_potion").map_or(ids.snowball, |v| v as u16),
        super::projectile::ThrowableKind::LingeringPotion(_) => ents.id("lingering_potion").map_or(ids.snowball, |v| v as u16),
        super::projectile::ThrowableKind::LlamaSpit => ents.id("llama_spit").map_or(ids.snowball, |v| v as u16),
    };
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let eid = *next_eid;
    *next_eid += 1;
    let mut e = Ent::new(eid, uuid::Uuid::new_v4(), ty, Kind::Throwable { kind, owner_eid }, pos, vel);
    e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
    e.sent_pos = pos;
    e.sent_vel = vel;
    e.spawn_data = owner_eid;
    if let Some(st) = item_meta {
        if let super::projectile::ThrowableKind::SplashPotion(pr) | super::projectile::ThrowableKind::LingeringPotion(pr) = kind {
            if pr.has_custom {
                let (contents, _) = st.potion_contents();
                entities.custom_potions.insert(eid, contents);
            }
        }
        e.spawn_meta = Some(crate::out::frame(crate::out::Meta::new(eid).item(8, st).finish()));
    }
    entities.spawn(e);
    eid
}

impl Entities {
    /// Vanilla `BowItem.releaseUsing` -> `Projectile.shootFromRotation` for player-fired arrows.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_player_arrow(
        &mut self,
        next_eid: &mut i32,
        owner_eid: i32,
        eye: [f64; 3],
        yaw_deg: f32,
        pitch_deg: f32,
        owner_vel: [f64; 3],
        owner_on_ground: bool,
        power: f32,
        pickup: u8,
        crit: bool,
        seed: u64,
        kind: super::projectile::ArrowKind,
        custom: Option<crate::potion::PotionContentsData>,
    ) -> i32 {
        let vel = super::projectile::shoot_from_rotation(yaw_deg, pitch_deg, 0.0, power * 3.0, 1.0, owner_vel, owner_on_ground, seed);
        let pos = [eye[0], eye[1] - 0.1, eye[2]];
        let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
        let eid = *next_eid;
        *next_eid += 1;
        let ty = match kind {
            super::projectile::ArrowKind::Spectral => rine_data::get().entities.id("spectral_arrow").map_or(ids().arrow, |v| v as u16),
            _ => ids().arrow,
        };
        let mut e = Ent::new(
            eid,
            uuid::Uuid::new_v4(),
            ty,
            Kind::Arrow { kind, owner_eid, damage: 2.0, in_ground: false, in_ground_time: 0, pickup, crit },
            pos,
            vel,
        );
        e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
        e.sent_pos = pos;
        e.sent_vel = vel;
        e.spawn_data = owner_eid;
        if let Some(c) = custom {
            let col = c.color();
            self.custom_potions.insert(eid, c);
            let mut m = crate::out::Meta::new(eid);
            if crit {
                m = m.byte(8, 1);
            }
            m = m.varint(11, col);
            e.spawn_meta = Some(crate::out::frame(m.finish()));
        }
        self.spawn(e);
        eid
    }

    /// Vanilla `SnowballItem`/`EggItem`/`EnderpearlItem.use` -> `Projectile.shootFromRotation`.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_throwable(
        &mut self,
        next_eid: &mut i32,
        kind: super::projectile::ThrowableKind,
        owner_eid: i32,
        eye: [f64; 3],
        yaw_deg: f32,
        pitch_deg: f32,
        owner_vel: [f64; 3],
        owner_on_ground: bool,
        seed: u64,
    ) -> i32 {
        let vel = super::projectile::shoot_from_rotation(yaw_deg, pitch_deg, 0.0, 1.5, 1.0, owner_vel, owner_on_ground, seed);
        let pos = [eye[0], eye[1] - 0.1, eye[2]];
        let ents = &rine_data::get().entities;
        let idt = ids();
        let ty = match kind {
            super::projectile::ThrowableKind::Snowball => idt.snowball,
            super::projectile::ThrowableKind::Egg => idt.egg,
            super::projectile::ThrowableKind::EnderPearl => idt.ender_pearl,
            super::projectile::ThrowableKind::ExperienceBottle => ents.id("experience_bottle").map_or(idt.snowball, |v| v as u16),
            super::projectile::ThrowableKind::SplashPotion { .. } => ents.id("splash_potion").map_or(idt.snowball, |v| v as u16),
            super::projectile::ThrowableKind::LingeringPotion { .. } => ents.id("lingering_potion").map_or(idt.snowball, |v| v as u16),
            super::projectile::ThrowableKind::LlamaSpit => ents.id("llama_spit").map_or(idt.snowball, |v| v as u16),
        };
        let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
        let eid = *next_eid;
        *next_eid += 1;
        let mut e = Ent::new(eid, uuid::Uuid::new_v4(), ty, Kind::Throwable { kind, owner_eid }, pos, vel);
        e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
        e.sent_pos = pos;
        e.sent_vel = vel;
        e.spawn_data = owner_eid;
        self.spawn(e);
        eid
    }
}

/// Packs spawn + metadata frames for an entity into a single contiguous `Bytes` buffer.
pub fn spawn_frame_packed(e: &Ent) -> Bytes {
    let mut buf = bytes::BytesMut::with_capacity(128);
    let v = (e.vel[0], e.vel[1], e.vel[2]);
    let data = match e.kind {
        Kind::Falling { state } => state as i32,
        _ => e.spawn_data,
    };
    let (yaw, pitch) = (e.rot[0], e.rot[1]);
    let head_yaw = match &e.kind {
        Kind::Mob(m) => m.y_head_rot,
        _ => yaw,
    };
    let (sx, sy, sz) = match &e.kind {
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) => {
            let bp = p.block_pos();
            (bp[0] as f64, bp[1] as f64, bp[2] as f64)
        }
        _ => (e.pos[0], e.pos[1], e.pos[2]),
    };
    let add = crate::out::add_entity(e.eid, e.uuid, e.ty as u32, sx, sy, sz, v, pitch, yaw, head_yaw, data);
    super::entity::push_framed(&mut buf, &add);
    match &e.kind {
        Kind::Item { stack, .. } => super::entity::push_framed(&mut buf, &crate::out::Meta::new(e.eid).item(8, stack).finish()),
        Kind::Tnt { fuse } => {
            let tnt = rine_data::get().blocks.default_state("tnt");
            super::entity::push_framed(&mut buf, &crate::out::Meta::new(e.eid).varint(8, *fuse).block_state(9, tnt).finish());
        }
        Kind::Mob(m) => {
            if let Some(raw) = m.spawn_metadata_raw(e.eid) {
                super::entity::push_framed(&mut buf, &raw);
            }
            if let Some(eq) = m.equip.as_deref() {
                if let Some(raw) = super::entity::ai::equip::spawn_equipment_packet_raw(e.eid, eq) {
                    super::entity::push_framed(&mut buf, &raw);
                }
            }
        }
        Kind::XpOrb { value, .. } => {
            super::entity::push_framed(&mut buf, &crate::out::Meta::new(e.eid).varint(8, *value).finish());
        }
        Kind::Arrow { kind, crit, .. } => {
            if e.spawn_meta.is_none() {
                let mut m = crate::out::Meta::new(e.eid);
                let mut any = false;
                if *crit {
                    m = m.byte(8, 1);
                    any = true;
                }
                if let super::projectile::ArrowKind::Tipped(pr) = kind {
                    if !pr.has_custom {
                        let c = pr.simple_contents();
                        if !c.is_empty() {
                            m = m.varint(11, c.color());
                            any = true;
                        }
                    }
                }
                if any {
                    super::entity::push_framed(&mut buf, &m.finish());
                }
            }
        }
        Kind::AreaEffectCloud(cloud) => {
            let m = cloud_spawn_meta(cloud, e.eid);
            buf.extend_from_slice(&m);
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => {
            if let Some(raw) = f.encode_spawn_meta(e.eid) {
                super::entity::push_framed(&mut buf, &raw);
            }
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) => {
            let raw = p.encode_spawn_meta(e.eid);
            super::entity::push_framed(&mut buf, &raw);
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) => {
            if let Some(raw) = stand.encode_spawn_meta(e.eid) {
                super::entity::push_framed(&mut buf, &raw);
            }
            if let Some(raw) = stand.encode_spawn_equipment_raw(e.eid) {
                super::entity::push_framed(&mut buf, &raw);
            }
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::EndCrystal { show_bottom, beam_target }) => {
            if let Some(raw) = super::entity::ai::misc_ent::encode_end_crystal_spawn_meta(e.eid, *show_bottom, *beam_target) {
                super::entity::push_framed(&mut buf, &raw);
            }
        }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Display(d)) => super::entity::push_framed(&mut buf, &d.encode_spawn_meta(e.eid)),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Interaction(i)) => super::entity::push_framed(&mut buf, &i.encode_spawn_meta(e.eid)),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Mannequin(m)) => super::entity::push_framed(&mut buf, &m.encode_spawn_meta(e.eid)),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Cushion(cs)) => super::entity::push_framed(&mut buf, &cs.encode_spawn_meta(e.eid)),
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::OminousItemSpawner { state, .. }) => super::entity::push_framed(&mut buf, &state.encode_spawn_meta(e.eid)),
        Kind::Minecart(mc) => buf.extend_from_slice(&mc.display_meta_frame(e.eid)),
        Kind::HurtingProj { kind: super::projectile::HurtingProjKind::WitherSkull { dangerous: true }, .. } => {
            if e.spawn_meta.is_none() {
                super::entity::push_framed(&mut buf, &crate::out::Meta::new(e.eid).boolean(8, true).finish());
            }
        }
        Kind::Falling { .. }
        | Kind::Throwable { .. }
        | Kind::HurtingProj { .. }
        | Kind::SpecialProj { .. }
        | Kind::Boat(_)
        | Kind::Utility(_)
        | Kind::Other { .. } => {}
    }
    if let Some(m) = &e.spawn_meta {
        buf.extend_from_slice(m);
    }
    buf.freeze()
}

/// Spawns a dispensed throwable projectile (XP bottle, potions, snowball, egg) and returns its LevelEvent id.
#[allow(clippy::too_many_arguments)]
pub fn dispense_throwable(entities: &mut Entities, next_eid: &mut i32, uk: crate::item_use::ItemUseKind, stack: &Stack, at: [f64; 3], yaw: f32, pitch: f32, seed: u64) -> i32 {
    let (tk, spd, meta_item) = match uk {
        crate::item_use::ItemUseKind::ExperienceBottle => (super::entity::ThrowableKind::ExperienceBottle, 1.375f32, false),
        crate::item_use::ItemUseKind::SplashPotion | crate::item_use::ItemUseKind::LingeringPotion => {
            let (contents, scale) = stack.potion_contents();
            let (pr, _) = crate::potion::PotionRef::from_contents(&contents, scale);
            let tk = if matches!(uk, crate::item_use::ItemUseKind::SplashPotion) { super::entity::ThrowableKind::SplashPotion(pr) } else { super::entity::ThrowableKind::LingeringPotion(pr) };
            (tk, 1.375, true)
        }
        _ if crate::combat_data::item(stack.item).is_snowball() => (super::entity::ThrowableKind::Snowball, 1.1, false),
        _ => (super::entity::ThrowableKind::Egg, 1.1, false),
    };
    let ms = meta_item.then(|| stack.with_count(1));
    spawn_throwable_with(entities, next_eid, tk, 0, at, yaw, pitch, 0.0, spd, [0.0; 3], true, ms.as_ref(), seed);
    1002
}

/// Encodes initial synched entity metadata (`DATA_RADIUS=8`, `DATA_WAITING=9`, `DATA_PARTICLE=10`) for `AreaEffectCloud`.
pub fn cloud_spawn_meta(cloud: &crate::potion::AreaEffectCloudState, eid: i32) -> Bytes {
    let mut m = crate::out::Meta::new(eid).float(8, cloud.radius.clamp(0.0, 32.0)).boolean(9, cloud.sent_waiting);
    let pt_reg = rine_data::get().registries.find("minecraft:particle_type");
    m = match cloud.effective_particle() {
        crate::potion::CloudParticle::DragonBreath(power) => m.particle_power(10, pt_reg.and_then(|r| r.id("minecraft:dragon_breath")).unwrap_or(15) as i32, power),
        crate::potion::CloudParticle::EntityEffect(color) => m.particle_color(10, pt_reg.and_then(|r| r.id("minecraft:entity_effect")).unwrap_or(28) as i32, color),
    };
    crate::out::frame(m.finish())
}

/// Spawns a firework rocket with exact vanilla `FireworkRocketEntity` synched metadata.
#[allow(clippy::too_many_arguments)]
pub fn spawn_firework_rocket(entities: &mut Entities, next_eid: &mut i32, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], stack: &Stack, attached: Option<(usize, i32)>, shot_at_angle: bool, seed: u64) -> i32 {
    spawn_firework_rocket_in(entities, next_eid, rine_world::DimensionId::Overworld, owner_eid, pos, vel, stack, attached, shot_at_angle, seed)
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_firework_rocket_in(entities: &mut Entities, next_eid: &mut i32, dim: rine_world::DimensionId, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], stack: &Stack, attached: Option<(usize, i32)>, shot_at_angle: bool, seed: u64) -> i32 {
    let (flight, explosions) = crate::item_use::firework_params(stack);
    let lifetime = crate::item_use::firework_lifetime(flight, seed);
    let ty = rine_data::get().entities.id("firework_rocket").unwrap_or(0) as u16;
    let eid = *next_eid;
    *next_eid += 1;
    let (attached_player, attached_eid) = (attached.map(|(s, _)| s), attached.map(|(_, id)| id));
    let mut e = Ent::new(eid, uuid::Uuid::new_v4(), ty, Kind::SpecialProj { kind: super::projectile::SpecialProjKind::FireworkRocket { lifetime, shot_at_angle, attached_player, attached_eid, explosions }, owner_eid }, pos, vel);
    e.dim = dim; e.sent_pos = pos; e.sent_vel = vel; e.spawn_data = owner_eid;
    let single = stack.with_count(1);
    e.spawn_meta = Some(crate::out::frame(crate::out::Meta::new(eid).item(8, &single)
            .optional_uint(9, attached_eid)
            .boolean(10, shot_at_angle)
            .finish(),
    ));
    entities.spawn(e);
    eid
}

/// Spawns a player-thrown `WindCharge` or other hurting projectile.
pub fn spawn_hurting_proj(
    entities: &mut Entities,
    next_eid: &mut i32,
    kind: super::projectile::HurtingProjKind,
    owner_eid: i32,
    pos: [f64; 3],
    vel: [f64; 3],
) -> i32 {
    let name = match kind {
        super::projectile::HurtingProjKind::WindCharge => "wind_charge",
        super::projectile::HurtingProjKind::BreezeWindCharge => "breeze_wind_charge",
        super::projectile::HurtingProjKind::SmallFireball => "small_fireball",
        super::projectile::HurtingProjKind::LargeFireball { .. } => "fireball",
        super::projectile::HurtingProjKind::DragonFireball => "dragon_fireball",
        super::projectile::HurtingProjKind::WitherSkull { .. } => "wither_skull",
    };
    let ty = rine_data::get().entities.id(name).unwrap_or(0) as u16;
    let eid = *next_eid;
    *next_eid += 1;
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let mut e = Ent::new(eid, uuid::Uuid::new_v4(), ty, Kind::HurtingProj { kind, owner_eid }, pos, vel);
    e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
    e.sent_pos = pos;
    e.sent_vel = vel;
    e.spawn_data = owner_eid;
    entities.spawn(e);
    eid
}

/// Spawns an arrow, spectral arrow, or trident along an explicit direction vector.
#[allow(clippy::too_many_arguments)]
pub fn spawn_directed_arrow(
    entities: &mut Entities,
    next_eid: &mut i32,
    owner_eid: i32,
    pos: [f64; 3],
    dir: [f64; 3],
    speed: f32,
    damage: f32,
    pickup: u8,
    crit: bool,
    kind: super::projectile::ArrowKind,
) -> i32 {
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-6);
    let s = speed as f64 / len;
    let vel = [dir[0] * s, dir[1] * s, dir[2] * s];
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let name = match kind {
        super::projectile::ArrowKind::Normal | super::projectile::ArrowKind::Tipped(_) => "arrow",
        super::projectile::ArrowKind::Spectral => "spectral_arrow",
        super::projectile::ArrowKind::Trident => "trident",
    };
    let ty = rine_data::get().entities.id(name).unwrap_or(ids().arrow as u32) as u16;
    let eid = *next_eid;
    *next_eid += 1;
    let mut e = Ent::new(
        eid,
        uuid::Uuid::new_v4(),
        ty,
        Kind::Arrow { kind, owner_eid, damage, in_ground: false, in_ground_time: 0, pickup, crit },
        pos,
        vel,
    );
    e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
    e.sent_pos = pos;
    e.sent_vel = vel;
    e.spawn_data = owner_eid;
    entities.spawn(e);
    eid
}

/// Spawns an `EyeOfEnder` projectile targeting `(target_x, target_z)`.
pub fn spawn_eye_of_ender(
    entities: &mut Entities,
    next_eid: &mut i32,
    owner_eid: i32,
    pos: [f64; 3],
    target_x: i32,
    target_z: i32,
    survive: bool,
) -> i32 {
    let ty = rine_data::get().entities.id("eye_of_ender").unwrap_or(0) as u16;
    let eid = *next_eid;
    *next_eid += 1;
    let mut e = Ent::new(
        eid,
        uuid::Uuid::new_v4(),
        ty,
        Kind::SpecialProj {
            kind: super::projectile::SpecialProjKind::EyeOfEnder { target_x, target_z, survive_after_death: survive },
            owner_eid,
        },
        pos,
        [0.0, 0.1, 0.0],
    );
    e.sent_pos = pos;
    e.spawn_data = owner_eid;
    entities.spawn(e);
    eid
}

/// Spawns a `FishingBobber` projectile (`FishingHook(Player, Level, luck, lureSpeed)`).
#[allow(clippy::too_many_arguments)]
pub fn spawn_fishing_bobber(
    entities: &mut Entities,
    next_eid: &mut i32,
    owner_eid: i32,
    dim: rine_world::DimensionId,
    player_pos: [f64; 3],
    eye_y: f64,
    yaw_deg: f32,
    pitch_deg: f32,
    luck: u8,
    lure_speed: u16,
    seed: u64,
) -> i32 {
    let ty = rine_data::get().entities.id("fishing_bobber").unwrap_or(0) as u16;
    let xr = (pitch_deg as f64).to_radians();
    let yr = (yaw_deg as f64).to_radians();
    let y_cos = (-yr - std::f64::consts::PI).cos();
    let y_sin = (-yr - std::f64::consts::PI).sin();
    let x_cos = -(-xr).cos();
    let x_sin = (-xr).sin();
    let pos = [player_pos[0] - y_sin * 0.3, eye_y, player_pos[2] - y_cos * 0.3];
    let my = if x_cos.abs() < 1e-6 {
        if x_sin > 0.0 { 5.0 } else { -5.0 }
    } else {
        (-(x_sin / x_cos)).clamp(-5.0, 5.0)
    };
    let (mx, mz) = (-y_sin, -y_cos);
    let dist = (mx * mx + my * my + mz * mz).sqrt().max(1e-6);
    let tri = |s: u64| 0.5 + 0.0103365 * (super::entity::rand_f64(s) - super::entity::rand_f64(s ^ 0x9E37_79B9_7F4A_7C15));
    let vel = [
        mx * (0.6 / dist + tri(seed.wrapping_add(1))),
        my * (0.6 / dist + tri(seed.wrapping_add(2))),
        mz * (0.6 / dist + tri(seed.wrapping_add(3))),
    ];
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let eid = *next_eid;
    *next_eid += 1;
    let mut e = Ent::new(
        eid,
        uuid::Uuid::new_v4(),
        ty,
        Kind::SpecialProj {
            kind: super::projectile::SpecialProjKind::FishingBobber(
                super::projectile::FishingBobberState::new(luck, lure_speed, seed ^ (eid as u64)),
            ),
            owner_eid,
        },
        pos,
        vel,
    );
    e.dim = dim;
    e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
    e.sent_pos = pos;
    e.sent_vel = vel;
    e.spawn_data = owner_eid;
    entities.spawn(e);
    eid
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init() {
        rine_data::init();
    }

    #[test]
    fn spawn_egg_lookup_and_custom_entity_data() {
        init();
        let d = rine_data::get();
        let pig_egg = Stack::new(d.items.by_name("pig_spawn_egg").unwrap().id, 1);
        let pig_ty = d.entities.id("pig").unwrap() as u16;
        let zombie_ty = d.entities.id("zombie").unwrap() as u16;
        assert_eq!(spawn_egg_entity_type(&pig_egg), Some(pig_ty));

        let c = crate::components::ids();
        let mut custom = pig_egg.clone();
        custom.set_component_nbt(
            c.entity_data,
            Tag::compound()
                .with("id", Tag::String("minecraft:zombie".into()))
                .with("NoGravity", Tag::Byte(1)),
        );
        custom.set_component_nbt(c.custom_name, Tag::String("Boss".into()));
        assert_eq!(spawn_egg_entity_type(&custom), Some(zombie_ty));

        let mut ents = Entities::default();
        let mut meta = AHashMap::new();
        assert!(spawn_from_egg(&mut ents, &mut meta, 1, 10, true, zombie_ty, [0.0, 64.0, 0.0], &custom, false, true).is_none());
        let id = spawn_from_egg(&mut ents, &mut meta, 2, 10, false, zombie_ty, [0.5, 64.0, 0.5], &custom, false, true).unwrap();
        let ent = ents.get(id).unwrap();
        assert_eq!(ent.ty, zombie_ty);
        let saved = save(ent, meta.get(&id));
        assert_eq!(saved.get("IsBaby"), Some(&Tag::Byte(1)));
        assert_eq!(saved.get("NoGravity"), Some(&Tag::Byte(1)));
        assert_eq!(saved.get("CustomName"), Some(&Tag::String("Boss".into())));

        // Right-clicking an AgeableMob (chicken) with its spawn egg produces a baby (`Age = -24000`, meta index 16).
        let chicken_egg = Stack::new(d.items.by_name("chicken_spawn_egg").unwrap().id, 1);
        let chicken_ty = d.entities.id("chicken").unwrap() as u16;
        let cid = spawn_from_egg(&mut ents, &mut meta, 3, 10, false, chicken_ty, [1.5, 64.0, 1.5], &chicken_egg, false, true).unwrap();
        let cent = ents.get(cid).unwrap();
        let crate::game::entity::Kind::Mob(cmob) = &cent.kind else { panic!("expected chicken mob") };
        assert!(cmob.is_baby);
        assert_eq!(cmob.baby_age, -24_000);
        assert_eq!(save(cent, meta.get(&cid)).get("Age"), Some(&Tag::Int(-24_000)));
        let cmeta = cmob.spawn_metadata_raw(cid).expect("baby chicken must emit metadata");
        assert!(cmeta.windows(3).any(|w| w == [16, 8, 1]));

        // Piglin baby uses `IsBaby` NBT and metadata index 17 (not 16).
        let piglin_egg = Stack::new(d.items.by_name("piglin_spawn_egg").unwrap().id, 1);
        let piglin_ty = d.entities.id("piglin").unwrap() as u16;
        let pid = spawn_from_egg(&mut ents, &mut meta, 4, 10, false, piglin_ty, [2.5, 64.0, 2.5], &piglin_egg, false, true).unwrap();
        let pent = ents.get(pid).unwrap();
        let crate::game::entity::Kind::Mob(pmob) = &pent.kind else { panic!("expected piglin mob") };
        assert!(pmob.is_baby);
        assert_eq!(save(pent, meta.get(&pid)).get("IsBaby"), Some(&Tag::Byte(1)));
        let pmeta = pmob.spawn_metadata_raw(pid).expect("baby piglin must emit metadata");
        assert!(pmeta.windows(3).any(|w| w == [17, 8, 1]));

        // Non-baby mobs (creeper) return None when clicking with spawn egg (`baby = true`).
        let creeper_egg = Stack::new(d.items.by_name("creeper_spawn_egg").unwrap().id, 1);
        let creeper_ty = d.entities.id("creeper").unwrap() as u16;
        assert!(spawn_from_egg(&mut ents, &mut meta, 5, 10, false, creeper_ty, [3.5, 64.0, 3.5], &creeper_egg, false, true).is_none());
    }

    #[test]
    fn block_state_codec_round_trips_default_and_non_default_states() {
        init();
        let b = &rine_data::get().blocks;
        let sand = b.default_state("sand");
        assert_eq!(block_state_tag(sand), Tag::String("minecraft:sand".into()));
        assert_eq!(block_state_from_tag(&Tag::String("minecraft:sand".into())), Some(sand));
        let lever = b.parse_state("lever[face=wall,facing=east,powered=true]").unwrap();
        let t = block_state_tag(lever);
        assert_eq!(t.get_str("id"), Some("minecraft:lever"));
        assert_eq!(block_state_from_tag(&t), Some(lever));
    }

    #[test]
    fn every_summonable_type_has_parsed_defaults() {
        init();
        let types = &rine_data::get().entities;
        // gone in the tick they are summoned, so vanilla cannot be read
        let short_lived = ["firework_rocket", "ominous_item_spawner"];
        let mut missing = Vec::new();
        for t in &types.list {
            let want = t.summon && !short_lived.contains(&t.name.as_str());
            assert_eq!(defaults(t.id as u16).is_some(), want, "{}", t.name);
            if let Some(d) = defaults(t.id as u16) {
                assert!(d.get("Tags").is_none() && d.get("NoGravity").is_none(), "{}", t.name);
                // the key table read from the source covers what vanilla saved
                for (k, _) in d.entries() {
                    if !types.knows_key(t.id, k) {
                        missing.push(format!("{} {}", t.name, k));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{missing:?}");
        assert!(matches!(other_kind(types.id("zombie").unwrap() as u16), Kind::Mob(_)));
        assert!(matches!(other_kind(types.id("marker").unwrap() as u16), Kind::Utility(_)));
    }

    #[test]
    fn hanging_entities_send_their_direction_in_the_spawn_packet() {
        init();
        let types = &rine_data::get().entities;
        for (name, snbt, want) in [("item_frame", "{Facing:5b}", 5), ("painting", "{facing:1b}", 4), ("painting", "{}", 3), ("zombie", "{}", 0)] {
            let ty = types.id(name).unwrap() as u16;
            let mut e = Ent::new(1, uuid::Uuid::nil(), ty, other_kind(ty), [0.0; 3], [0.0; 3]);
            load(&mut e, &mut EntMeta::default(), &rine_command::args::snbt::parse_str(snbt).unwrap());
            assert_eq!(e.spawn_data, want, "{name} {snbt}");
        }
    }

    #[test]
    fn zombie_saves_vanilla_keys_and_coerces_merged_values() {
        init();
        let zombie = rine_data::get().entities.id("zombie").unwrap() as u16;
        let mut e = Ent::new(1, uuid::Uuid::nil(), zombie, other_kind(zombie), [0.0; 3], [0.0; 3]);
        let mut m = EntMeta::default();
        let input = rine_command::args::snbt::parse_str("{Health:5,IsBaby:1,NoGravity:1b,Tags:[a,a,b],Unknown:\"x\",equipment:{head:{id:\"minecraft:diamond_helmet\",count:1}}}").unwrap();
        load(&mut e, &mut m, &input);
        let out = save(&e, Some(&m));
        assert_eq!(out.get("Health"), Some(&Tag::Float(5.0)));
        assert_eq!(out.get("IsBaby"), Some(&Tag::Byte(1)));
        assert_eq!(out.get("NoGravity"), Some(&Tag::Byte(1)));
        assert_eq!(out.get_list("Tags").len(), 2);
        assert_eq!(out.get("CanBreakDoors"), Some(&Tag::Byte(0)));
        assert_eq!(out.get("Air"), Some(&Tag::Short(300)));
        assert!(out.get("Silent").is_none(), "Silent is only written when set");
        assert!(out.get("Unknown").is_none(), "vanilla drops keys the type does not know");
        assert!(out.get("equipment").is_some_and(|q| q.get("head").is_some()), "optional known keys are kept");
        assert!(e.spawn_meta.is_some());
    }
}
