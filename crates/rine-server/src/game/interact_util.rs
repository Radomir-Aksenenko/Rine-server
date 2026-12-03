//! Pure combat/interaction utility helpers without `Game` coupling.

use crate::game::blocks::dig::has_enchant;
use crate::game::cmd::commands::effect::{State as EffectState, ATTR_ATTACK_SPEED};
use crate::out;
use crate::stack::Stack;

#[inline]
pub(super) fn has_silk_touch(st: &Stack) -> bool {
    has_enchant(st, "silk_touch", "minecraft:silk_touch")
}

#[inline]
pub(super) fn has_vanishing_curse(st: &Stack) -> bool {
    has_enchant(st, "vanishing_curse", "minecraft:vanishing_curse")
}

/// `Player.getCurrentItemAttackStrengthDelay`: `20.0 / attack_speed`.
#[inline]
pub(super) fn attack_delay_ticks(fx: &EffectState, eid: i32) -> f32 {
    let spd = fx.attr_value(eid, ATTR_ATTACK_SPEED) as f32;
    if spd <= 0.001 { 20.0 } else { 20.0 / spd }
}

/// Source metadata for `ClientboundDamageEventPacket` & knockback.
#[derive(Clone, Copy, Default)]
pub(super) struct DamageCtx {
    pub cause_eid: Option<i32>,
    pub direct_eid: Option<i32>,
    pub source_pos: Option<[f64; 3]>,
    pub knock_from: Option<[f64; 3]>,
}

impl DamageCtx {
    #[inline]
    pub fn direct_entity(eid: i32, pos: [f64; 3]) -> Self {
        Self { cause_eid: Some(eid), direct_eid: Some(eid), source_pos: None, knock_from: Some(pos) }
    }
}

/// Encodes `ClientboundDamageEventPacket` with distinct `cause_id`, `direct_id`, and optional `source_pos`.
pub(super) fn encode_damage_event(
    eid: i32,
    ty: i32,
    cause_eid: Option<i32>,
    direct_eid: Option<i32>,
    source_pos: Option<[f64; 3]>,
) -> bytes::Bytes {
    let cause_id = cause_eid.map_or(0, |e| e + 1);
    let direct_id = direct_eid.map_or(0, |e| e + 1);
    out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_DAMAGE_EVENT, |b| {
        use rine_protocol::Writer;
        b.w_varint(eid);
        b.w_varint(ty);
        b.w_varint(cause_id);
        b.w_varint(direct_id);
        if let Some(pos) = source_pos {
            b.w_bool(true);
            b.w_f64(pos[0]);
            b.w_f64(pos[1]);
            b.w_f64(pos[2]);
        } else {
            b.w_bool(false);
        }
    }))
}

/// Vanilla `DamageEffects.sound()` mapping for player hurt sounds.
#[inline]
pub(super) fn player_hurt_sound(cause: &str) -> &'static str {
    match cause {
        "campfire" | "fireball" | "hot_floor" | "in_fire" | "lava" | "on_fire" | "sulfur_cube_hot" | "unattributed_fireball" => {
            "minecraft:entity.player.hurt_on_fire"
        }
        "drown" => "minecraft:entity.player.hurt_drown",
        "freeze" => "minecraft:entity.player.hurt_freeze",
        "sweet_berry_bush" => "minecraft:entity.player.hurt_sweet_berry_bush",
        _ => "minecraft:entity.player.hurt",
    }
}

pub(super) fn squid_ink_fx(mty: u16, pos: [f64; 3]) -> (&'static str, Option<bytes::Bytes>) {
    let is_glow = rine_data::get().entities.list.get(mty as usize).is_some_and(|e| e.name == "glow_squid");
    let snd = if is_glow { "minecraft:entity.glow_squid.squirt" } else { "minecraft:entity.squid.squirt" };
    let pname = if is_glow { "minecraft:glow_squid_ink" } else { "minecraft:squid_ink" };
    let pkt = rine_data::get().registries.id("minecraft:particle_type", pname).map(|pid| {
        out::frame(out::level_particles(pid, false, [pos[0], pos[1] + 0.5, pos[2]], [0.35, 0.35, 0.35], 0.1, 30))
    });
    (snd, pkt)
}
