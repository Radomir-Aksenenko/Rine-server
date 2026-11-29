//! Vanilla 26.3 decoration & utility entities covering all remaining 16 non-mob entity types:
//! - `area_effect_cloud` (`AreaEffectCloud`)
//! - `end_crystal` (`EndCrystal`)
//! - `lightning_bolt` (`LightningBolt` + vanilla Creeper/Pig/Villager lightning transformations)
//! - `armor_stand` (`ArmorStand`), `mannequin`
//! - `item_frame`, `glow_item_frame`, `painting`, `leash_knot`, `cushion`
//! - `block_display`, `item_display`, `text_display`, `interaction`, `marker`, `ominous_item_spawner`

use super::path_type::BlockLookup;

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum UtilityKind {
    AreaEffectCloud {
        radius: f32,
        radius_per_tick: f32,
        duration: i32,
        wait_time: i32,
        effect_id: u8,
        amplifier: u8,
    },
    EndCrystal {
        show_bottom: bool,
    },
    LightningBolt {
        life: i8,
        visual_only: bool,
    },
    ArmorStand {
        small: bool,
        marker: bool,
        no_base_plate: bool,
        health: f32,
    },
    ItemFrame {
        glow: bool,
        facing: u8,
        rotation: u8,
        item_id: u32,
    },
    Painting {
        facing: u8,
        variant: u16,
    },
    HangingStatic, // leash_knot, cushion
    OminousItemSpawner {
        spawn_after: i32,
    },
    DisplayOrMarker, // block_display, item_display, text_display, interaction, marker, mannequin
}

pub fn classify_utility(name: &str) -> Option<UtilityKind> {
    match name {
        "area_effect_cloud" => Some(UtilityKind::AreaEffectCloud {
            radius: 3.0,
            radius_per_tick: -0.005,
            duration: 600,
            wait_time: 20,
            effect_id: 0,
            amplifier: 0,
        }),
        "end_crystal" => Some(UtilityKind::EndCrystal { show_bottom: true }),
        "lightning_bolt" => Some(UtilityKind::LightningBolt { life: 2, visual_only: false }),
        "armor_stand" => Some(UtilityKind::ArmorStand {
            small: false,
            marker: false,
            no_base_plate: false,
            health: 20.0,
        }),
        "item_frame" => Some(UtilityKind::ItemFrame { glow: false, facing: 1, rotation: 0, item_id: 0 }),
        "glow_item_frame" => Some(UtilityKind::ItemFrame { glow: true, facing: 1, rotation: 0, item_id: 0 }),
        "painting" => Some(UtilityKind::Painting { facing: 2, variant: 0 }),
        "leash_knot" | "cushion" => Some(UtilityKind::HangingStatic),
        "ominous_item_spawner" => Some(UtilityKind::OminousItemSpawner { spawn_after: 60 }),
        "block_display" | "item_display" | "text_display" | "interaction" | "marker" | "mannequin" => {
            Some(UtilityKind::DisplayOrMarker)
        }
        _ => None,
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum UtilityTickOut {
    None,
    LightningStrike { pos: [f64; 3], visual_only: bool },
    AreaCloudPulse { pos: [f64; 3], radius: f32, effect_id: u8, amplifier: u8 },
    OminousSpawnItem { pos: [f64; 3] },
    FrameDetached { pos: [f64; 3], glow: bool, item_id: u32 },
}

use super::path_type::ChunkBlockCache;

/// Steps one tick of a utility/decoration entity in parallel.
pub fn step_utility(
    cache: &mut ChunkBlockCache<'_>,
    age: i32,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    on_ground: &mut bool,
    no_gravity: bool,
    removed: &mut bool,
    kind: &mut UtilityKind,
) -> UtilityTickOut {
    match kind {
        UtilityKind::AreaEffectCloud { radius, radius_per_tick, duration, wait_time, effect_id, amplifier } => {
            if age >= *wait_time + *duration {
                *removed = true;
                return UtilityTickOut::None;
            }
            if age >= *wait_time {
                *radius += *radius_per_tick;
                if *radius < 0.5 {
                    *removed = true;
                    return UtilityTickOut::None;
                }
                if age % 5 == 0 {
                    return UtilityTickOut::AreaCloudPulse {
                        pos: *pos,
                        radius: *radius,
                        effect_id: *effect_id,
                        amplifier: *amplifier,
                    };
                }
            }
            UtilityTickOut::None
        }
        UtilityKind::LightningBolt { life, visual_only } => {
            let out = if *life == 2 {
                UtilityTickOut::LightningStrike { pos: *pos, visual_only: *visual_only }
            } else {
                UtilityTickOut::None
            };
            *life -= 1;
            if *life < 0 {
                *removed = true;
            }
            out
        }
        UtilityKind::ArmorStand { marker, .. } => {
            if !*marker && !no_gravity {
                vel[1] = (vel[1] - 0.08) * 0.98;
                let _ = crate::game::entity::move_box_cached(cache, pos, vel, 0.0, 0.5, 1.975, on_ground, 0.0);
                vel[0] *= 0.91;
                vel[2] *= 0.91;
            }
            UtilityTickOut::None
        }
        UtilityKind::ItemFrame { glow, facing, item_id, .. } => {
            // Check support block every 100 ticks (matching vanilla `HangingEntity.tick`)
            if age > 0 && age % 100 == 0 {
                let (dx, dy, dz) = match *facing {
                    0 => (0, 1, 0),  // DOWN -> attached above
                    1 => (0, -1, 0), // UP -> attached below
                    2 => (0, 0, 1),  // NORTH -> attached south
                    3 => (0, 0, -1), // SOUTH -> attached north
                    4 => (1, 0, 0),  // WEST -> attached east
                    5 => (-1, 0, 0), // EAST -> attached west
                    _ => (0, -1, 0),
                };
                let bx = pos[0].floor() as i32 + dx;
                let by = pos[1].floor() as i32 + dy;
                let bz = pos[2].floor() as i32 + dz;
                if cache.get_block(bx, by, bz) == 0 {
                    *removed = true;
                    return UtilityTickOut::FrameDetached { pos: *pos, glow: *glow, item_id: *item_id };
                }
            }
            UtilityTickOut::None
        }
        UtilityKind::OminousItemSpawner { spawn_after } => {
            if age >= *spawn_after {
                *removed = true;
                return UtilityTickOut::OminousSpawnItem { pos: *pos };
            }
            UtilityTickOut::None
        }
        UtilityKind::EndCrystal { .. }
        | UtilityKind::Painting { .. }
        | UtilityKind::HangingStatic
        | UtilityKind::DisplayOrMarker => UtilityTickOut::None,
    }
}
