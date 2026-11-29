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
        "splash_potion" => return Kind::Throwable { kind: ThrowableKind::SplashPotion { effect: 0 }, owner_eid: 0 },
        "lingering_potion" => return Kind::Throwable { kind: ThrowableKind::LingeringPotion { effect: 0 }, owner_eid: 0 },
        "llama_spit" => return Kind::Throwable { kind: ThrowableKind::LlamaSpit, owner_eid: 0 },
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
        "fishing_bobber" => return Kind::SpecialProj { kind: SpecialProjKind::FishingBobber { in_water: false }, owner_eid: 0 },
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

/// `LivingEntity.aiStep` + `travelInAir` with no input, as for a mob whose AI
/// does not run: tiny speeds snap to zero, move, then gravity and drag.
/// Fluids, effects and attribute modifiers are not applied yet.
pub fn travel_no_ai(w: &super::world::World, e: &mut Ent) {
    for v in &mut e.vel {
        if v.abs() < 0.003 {
            *v = 0.0;
        }
    }
    let gravity = !e.no_gravity && defaults_table().get(e.ty as usize).and_then(|d| d.as_ref()).is_some_and(|d| d.gravity);
    let block_friction = if e.on_ground {
        // getBlockPosBelowThatAffectsMyMovement: 0.500001 below the feet
        let st = w.get_block(e.pos[0].floor() as i32, (e.pos[1] - 0.500001).floor() as i32, e.pos[2].floor() as i32);
        friction_of(rine_data::get().blocks.state(st).block)
    } else {
        1.0
    };
    super::entity::move_ent(w, e);
    let f = (block_friction * 0.91) as f64;
    let vy = if gravity { e.vel[1] - 0.08 } else { e.vel[1] };
    e.vel = [e.vel[0] * f, vy * 0.98f32 as f64, e.vel[2] * f];
    // At rest on the ground every further tick repeats the same state
    // (vy settles at -0.0784): sleep until the block below changes.
    if e.on_ground && e.vel[0] == 0.0 && e.vel[2] == 0.0 {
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
        // Sync live Fire / Air on save for living mobs
        for (k, v) in &mut c {
            if k == "Fire" {
                *v = Tag::Short(mob.fire_ticks);
            } else if k == "Air" {
                *v = Tag::Short(mob.air_supply);
            }
        }
    }
    let types = &rine_data::get().entities;
    // addAdditionalSaveData of the simulated types
    match &e.kind {
        Kind::Item { stack, pickup_delay } => {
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
            put(&mut c, "Health", Tag::Float(mob.health));
            put(&mut c, "HurtTime", Tag::Short(mob.hurt_time as i16));
            put(&mut c, "DeathTime", Tag::Short(mob.death_time as i16));
            put(&mut c, "PersistenceRequired", Tag::bool(mob.persistence_required));
            put(&mut c, "LeftHanded", Tag::bool(mob.left_handed));
            if mob.no_ai {
                put(&mut c, "NoAI", Tag::bool(true));
            }
            if types.knows_key(e.ty as u32, "IsBaby") {
                put(&mut c, "IsBaby", Tag::bool(mob.is_baby));
            }
            if super::entity::ai::mobs::profile(e.ty).archetype == super::entity::ai::mobs::MobArchetype::Creeper {
                put(&mut c, "powered", Tag::bool(mob.powered));
                put(&mut c, "Fuse", Tag::Short(mob.max_swell as i16));
                put(&mut c, "ExplosionRadius", Tag::Byte(mob.explosion_radius as i8));
                put(&mut c, "ignited", Tag::bool(mob.ignited));
            }
            if super::entity::ai::mobs::profile(e.ty).archetype == super::entity::ai::mobs::MobArchetype::Slime {
                put(&mut c, "Size", Tag::Int(i32::from(mob.slime_size.saturating_sub(1))));
            }
            if super::entity::ai::mobs::profile(e.ty).archetype == super::entity::ai::mobs::MobArchetype::Sheep {
                put(&mut c, "Sheared", Tag::bool(mob.sheared));
            }
        }
        Kind::Arrow { damage, in_ground, in_ground_time, pickup, crit, .. } => {
            put(&mut c, "damage", Tag::Double(f64::from(*damage)));
            put(&mut c, "inGround", Tag::bool(*in_ground));
            put(&mut c, "life", Tag::Short(*in_ground_time as i16));
            put(&mut c, "pickup", Tag::Byte(*pickup as i8));
            put(&mut c, "crit", Tag::bool(*crit));
        }
        Kind::XpOrb { value, count } => {
            put(&mut c, "Age", Tag::Short(e.age as i16));
            put(&mut c, "Health", Tag::Short(5));
            put(&mut c, "Value", Tag::Int(*value));
            put(&mut c, "Count", Tag::Int(*count as i32));
        }
        Kind::Minecart(mc) if mc.kind == super::entity::ai::vehicle::MinecartKind::Tnt => {
            put(&mut c, "fuse", Tag::Int(mc.fuse));
        }
        Kind::Throwable { .. }
        | Kind::HurtingProj { .. }
        | Kind::SpecialProj { .. }
        | Kind::Boat(_)
        | Kind::Minecart(_)
        | Kind::Utility(_)
        | Kind::Other { .. } => {}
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
        Kind::Item { stack, pickup_delay } => {
            own = &["Age", "PickupDelay", "Item"];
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
                "Health",
                "HurtTime",
                "DeathTime",
                "NoAI",
                "PersistenceRequired",
                "LeftHanded",
                "IsBaby",
                "powered",
                "Fuse",
                "ExplosionRadius",
                "ignited",
                "Size",
                "Sheared",
            ];
            let hp_default = super::entity::ai::mobs::profile(ty_id).max_health;
            mob.health = t.get("Health").and_then(Tag::as_float).unwrap_or(hp_default);
            mob.hurt_time = t.get_short_or("HurtTime", 0) as i32;
            mob.death_time = t.get_short_or("DeathTime", 0) as i32;
            mob.dead = mob.health <= 0.0;
            mob.no_ai = t.get_bool_or("NoAI", false);
            mob.persistence_required = t.get_bool_or("PersistenceRequired", false);
            mob.left_handed = t.get_bool_or("LeftHanded", false);
            if types.knows_key(ty_id as u32, "IsBaby") {
                mob.is_baby = t.get_bool_or("IsBaby", false);
            }
            if super::entity::ai::mobs::profile(ty_id).archetype == super::entity::ai::mobs::MobArchetype::Creeper {
                mob.powered = t.get_bool_or("powered", false);
                mob.max_swell = t.get_short_or("Fuse", 30).max(1) as i32;
                mob.explosion_radius = t.get("ExplosionRadius").and_then(Tag::as_byte).unwrap_or(3).max(0) as u8;
                mob.ignited = t.get_bool_or("ignited", false);
            }
            if super::entity::ai::mobs::profile(ty_id).archetype == super::entity::ai::mobs::MobArchetype::Slime {
                if let Some(sz) = t.get("Size").and_then(Tag::as_int) {
                    mob.set_slime_size((sz + 1).clamp(1, 127) as u8);
                }
            }
            if super::entity::ai::mobs::profile(ty_id).archetype == super::entity::ai::mobs::MobArchetype::Sheep {
                mob.sheared = t.get_bool_or("Sheared", false);
            }
            mob.fire_ticks = m.fire;
            mob.air_supply = m.air;
            mob.fall_distance = m.fall_distance;
            mob.y_head_rot = e.rot[0];
            mob.y_body_rot = e.rot[0];
            mob.sent_rot = e.rot;
            mob.sent_head_rot = e.rot[0];
            mob.sent_health = mob.health;
        }
        Kind::Arrow { damage, in_ground, in_ground_time, pickup, crit, .. } => {
            own = &["damage", "inGround", "life", "pickup", "crit"];
            *damage = t.get("damage").and_then(Tag::as_double).unwrap_or(2.0) as f32;
            *in_ground = t.get_bool_or("inGround", false);
            *in_ground_time = t.get_short_or("life", 0).max(0) as u16;
            *pickup = t.get("pickup").and_then(Tag::as_byte).unwrap_or(0).clamp(0, 2) as u8;
            *crit = t.get_bool_or("crit", false);
        }
        Kind::XpOrb { value, count } => {
            own = &["Age", "Health", "Value", "Count"];
            e.age = t.get_short_or("Age", 0) as i32;
            *value = t.get_int_or("Value", 1).max(0);
            *count = t.get_int_or("Count", 1).clamp(1, u16::MAX as i32) as u16;
        }
        Kind::Minecart(mc) if mc.kind == super::entity::ai::vehicle::MinecartKind::Tnt => {
            own = &["fuse"];
            mc.fuse = t.get_int_or("fuse", -1);
        }
        Kind::Throwable { .. }
        | Kind::HurtingProj { .. }
        | Kind::SpecialProj { .. }
        | Kind::Boat(_)
        | Kind::Minecart(_)
        | Kind::Utility(_)
        | Kind::Other { .. } => {}
    }

    // Keys the type does not know are dropped, as vanilla drops them.
    let def = defaults(e.ty);
    let mut extra: Vec<(String, Tag)> = Vec::new();
    for (k, v) in t.entries() {
        if BASE.contains(&k.as_str()) || own.contains(&k.as_str()) {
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
    e.spawn_data = spawn_data(e.ty, m.extra.as_ref());
    e.spawn_meta = meta_frame(e, m);
    e.asleep = false;
}

/// `data` of `ClientboundAddEntityPacket` from `getAddEntityPacket`: the 3D
/// direction for item frames (`Facing`) and paintings (`facing`, 2D).
fn spawn_data(ty: u16, extra: Option<&Tag>) -> i32 {
    let name = rine_data::get().entities.list[ty as usize].name.as_str();
    let get = |k: &str| extra.and_then(|t| t.get(k)).and_then(Tag::as_int);
    match name {
        "item_frame" | "glow_item_frame" => get("Facing").filter(|d| (0..6).contains(d)).unwrap_or(0),
        // Direction.from2DDataValue: south, west, north, east -> 3, 4, 2, 5
        "painting" => [3, 4, 2, 5][get("facing").unwrap_or(0).rem_euclid(4) as usize],
        _ => 0,
    }
}

/// Base synched data that differs from the defaults (`Entity.defineSynchedData`):
/// 0 shared flags (glowing), 1 air, 2 custom name, 3 name visible, 4 silent,
/// 5 no gravity, 7 ticks frozen. Encoded once; `None` when all are default.
pub fn meta_frame(e: &Ent, m: &EntMeta) -> Option<Bytes> {
    let default = !m.glowing && m.air == 300 && m.custom_name.is_none() && !m.custom_name_visible && !m.silent && !e.no_gravity && m.ticks_frozen == 0;
    if default {
        return None;
    }
    let mut b = crate::out::Meta::new(e.eid);
    if m.glowing {
        b = b.byte(0, 0x40);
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
        Kind::Item { stack: Stack::EMPTY, pickup_delay: 0 }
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

/// Extracts the `"Entities"` list from an Anvil entity chunk compound.
pub fn decode_entity_chunk_nbt(tag: &Tag) -> Vec<Tag> {
    tag.get_list("Entities").to_vec()
}

/// Spawns decoded entities from newly loaded Anvil entity chunks, deduplicating by UUID.
pub fn spawn_loaded_entities(
    ents: &mut Entities,
    next_eid: &mut i32,
    ent_meta: &mut AHashMap<i32, EntMeta>,
    loaded: Vec<(ChunkPos, Vec<Tag>)>,
) {
    if loaded.is_empty() {
        return;
    }
    let mut live_uuids: AHashSet<uuid::Uuid> = ents.list.iter().filter(|e| !e.removed).map(|e| e.uuid).collect();
    for (_cp, tags) in loaded {
        for tag in &tags {
            if let Some(u) = tag.get("UUID").and_then(uuid_from_tag) {
                if !live_uuids.insert(u) {
                    continue;
                }
            }
            if let Some((e, meta)) = decode_saved_entity(tag, next_eid) {
                let eid = e.eid;
                live_uuids.insert(e.uuid);
                ents.spawn(e);
                ent_meta.insert(eid, meta);
            }
        }
    }
}

/// Snapshots all live saveable entities grouped by chunk for `chunks` (including empty entries so cleared chunks update disk).
pub fn snapshot_chunk_entities(
    ents: &Entities,
    ent_meta: &AHashMap<i32, EntMeta>,
    chunks: impl IntoIterator<Item = ChunkPos>,
) -> Vec<(ChunkPos, Vec<Tag>)> {
    let mut by_chunk: AHashMap<ChunkPos, Vec<Tag>> = chunks.into_iter().map(|cp| (cp, Vec::new())).collect();
    if by_chunk.is_empty() {
        return Vec::new();
    }
    for e in &ents.list {
        if e.removed || !e.info().save {
            continue;
        }
        let cp = e.chunk();
        if let Some(bucket) = by_chunk.get_mut(&cp) {
            bucket.push(save_with_id(e, ent_meta.get(&e.eid)));
        }
    }
    by_chunk.into_iter().collect()
}

/// Serializes and marks removed all entities inside `unloaded` chunks.
pub fn unload_chunk_entities(
    ents: &mut Entities,
    ent_meta: &AHashMap<i32, EntMeta>,
    unloaded: &[ChunkPos],
) -> Vec<(ChunkPos, Vec<Tag>)> {
    if unloaded.is_empty() {
        return Vec::new();
    }
    let mut by_chunk: AHashMap<ChunkPos, Vec<Tag>> = unloaded.iter().copied().map(|cp| (cp, Vec::new())).collect();
    for e in &mut ents.list {
        if e.removed {
            continue;
        }
        let cp = e.chunk();
        if let Some(bucket) = by_chunk.get_mut(&cp) {
            if e.info().save {
                bucket.push(save_with_id(e, ent_meta.get(&e.eid)));
            }
            e.removed = true;
        }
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
    let info = rine_data::get().entities.get(ty as u32)?;
    if !info.peaceful && peaceful {
        return None;
    }
    let kind = other_kind(ty);
    let seed = tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
    let yaw = (super::entity::rand_f64(seed) as f32) * 360.0 - 180.0;
    let mut e = Ent::new(eid, uuid::Uuid::new_v4(), ty, kind, pos, [0.0; 3]);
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
    if let Some(cn) = stack.component_nbt(c.custom_name) {
        super::blockent::put(&mut load_tag, "CustomName", cn.clone());
        has_tag = true;
    }
    if baby {
        super::blockent::put(&mut load_tag, "Age", Tag::Int(-24000));
        super::blockent::put(&mut load_tag, "IsBaby", Tag::Byte(1));
        has_tag = true;
    }
    if has_tag {
        load(&mut e, &mut meta, &load_tag);
    }
    e.pos = pos;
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
        super::projectile::ThrowableKind::SplashPotion { .. } => ents.id("splash_potion").map_or(ids.snowball, |v| v as u16),
        super::projectile::ThrowableKind::LingeringPotion { .. } => ents.id("lingering_potion").map_or(ids.snowball, |v| v as u16),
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
        e.spawn_meta = Some(crate::out::frame(crate::out::Meta::new(eid).item(8, st).finish()));
    }
    entities.spawn(e);
    eid
}

/// Spawns a firework rocket with exact vanilla `FireworkRocketEntity` synched metadata.
#[allow(clippy::too_many_arguments)]
pub fn spawn_firework_rocket(
    entities: &mut Entities,
    next_eid: &mut i32,
    owner_eid: i32,
    pos: [f64; 3],
    vel: [f64; 3],
    stack: &Stack,
    attached: Option<(usize, i32)>,
    shot_at_angle: bool,
    seed: u64,
) -> i32 {
    let (flight, explosions) = crate::item_use::firework_params(stack);
    let lifetime = crate::item_use::firework_lifetime(flight, seed);
    let ty = rine_data::get().entities.id("firework_rocket").unwrap_or(0) as u16;
    let eid = *next_eid;
    *next_eid += 1;
    let attached_player = attached.map(|(s, _)| s);
    let attached_eid = attached.map(|(_, id)| id);
    let mut e = Ent::new(
        eid,
        uuid::Uuid::new_v4(),
        ty,
        Kind::SpecialProj {
            kind: super::projectile::SpecialProjKind::FireworkRocket {
                lifetime,
                shot_at_angle,
                attached_player,
                attached_eid,
                explosions,
            },
            owner_eid,
        },
        pos,
        vel,
    );
    e.sent_pos = pos;
    e.sent_vel = vel;
    e.spawn_data = owner_eid;
    let single = stack.with_count(1);
    e.spawn_meta = Some(crate::out::frame(
        crate::out::Meta::new(eid)
            .item(8, &single)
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
        super::projectile::ArrowKind::Normal => "arrow",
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

/// Spawns a `FishingBobber` projectile (`FishingHook`).
pub fn spawn_fishing_bobber(
    entities: &mut Entities,
    next_eid: &mut i32,
    owner_eid: i32,
    eye: [f64; 3],
    yaw_deg: f32,
    pitch_deg: f32,
    seed: u64,
) -> i32 {
    let ty = rine_data::get().entities.id("fishing_bobber").unwrap_or(0) as u16;
    let vel = super::projectile::shoot_from_rotation(yaw_deg, pitch_deg, 0.0, 0.8, 1.0, [0.0; 3], true, seed);
    let pos = [eye[0], eye[1] - 0.1, eye[2]];
    let eid = *next_eid;
    *next_eid += 1;
    let mut e = Ent::new(
        eid,
        uuid::Uuid::new_v4(),
        ty,
        Kind::SpecialProj { kind: super::projectile::SpecialProjKind::FishingBobber { in_water: false }, owner_eid },
        pos,
        vel,
    );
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
