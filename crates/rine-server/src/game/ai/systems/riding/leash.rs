//! Vanilla 26.3 `Leashable` (`net.minecraft.world.entity.Leashable`) and
//! `LeashFenceKnotEntity` (`net.minecraft.world.entity.decoration.LeashFenceKnotEntity`).
//!
//! Supports:
//! - Player -> Mob/Boat leashing (`lead` item)
//! - Fence knot creation, transfer, survival check on `#minecraft:fences`, and cleanup
//! - Entity-to-entity leashing including Vanilla 26.3 quad leash (`HappyGhast` + boats/mobs)
//! - Elastic spring pull (`LEASH_ELASTIC_DIST = 6.0`) and snap (`LEASH_TOO_FAR_DIST = 12.0`)
//! - `ClientboundSetEntityLinkPacket` (`C_SET_ENTITY_LINK`) encoding and NBT `leash` codec

use ahash::AHashMap;
use bytes::Bytes;
use rine_protocol::nbt::Tag;
use rine_protocol::{BlockPos, Writer};
use rine_world::DimensionId;
use uuid::Uuid;

/// Vanilla 26.3 `Leashable.LEASH_TOO_FAR_DIST` (snap distance in blocks).
pub const LEASH_SNAP_DIST: f64 = 12.0;
/// Vanilla 26.3 `Leashable.LEASH_ELASTIC_DIST` (elastic spring onset distance).
pub const LEASH_ELASTIC_DIST: f64 = 6.0;
/// Vanilla 26.3 `Leashable.STIFFNESS`.
pub const LEASH_STIFFNESS: f64 = 0.11;
/// Vanilla 26.3 `Leashable.SPRING_DAMPENING`.
pub const LEASH_SPRING_DAMPENING: f64 = 0.7;

/// Active leash target of a leashed entity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeashTarget {
    Entity { holder_eid: i32, holder_uuid: Option<Uuid> },
    Knot { knot_eid: i32, fence_pos: BlockPos },
}

impl LeashTarget {
    #[inline]
    pub const fn holder_eid(&self) -> i32 {
        match *self {
            Self::Entity { holder_eid, .. } => holder_eid,
            Self::Knot { knot_eid, .. } => knot_eid,
        }
    }
}

/// Stored leash link for one leashed entity.
#[derive(Clone, Debug)]
pub struct LeashEntry {
    pub dim: DimensionId,
    pub target: LeashTarget,
    pub quad: bool,
}

/// Output produced by one tick of `LeashManager::tick`.
#[derive(Default)]
pub struct LeashTickOut {
    /// `(leashee_eid, dv)` elastic pull impulse to apply to entity velocity.
    pub impulses: Vec<(i32, [f64; 3])>,
    /// `(leashee_eid, dim, drop_pos, drop_lead)` for snapped or holder-lost leashes.
    pub broken: Vec<(i32, DimensionId, [f64; 3], bool)>,
    /// `(leashee_eid, frame)` `C_SET_ENTITY_LINK` unlink packets to broadcast.
    pub link_packets: Vec<(i32, Bytes)>,
    /// Empty `leash_knot` EIDs to discard after losing their last attached entity.
    pub empty_knots: Vec<i32>,
}

/// Encodes Vanilla `ClientboundSetEntityLinkPacket` (`C_SET_ENTITY_LINK`):
/// `source_id` (leashed entity), `dest_id` (holder entity, or `0` to detach).
#[inline]
pub fn entity_link_frame(leashee_eid: i32, holder_eid: i32) -> Bytes {
    crate::out::frame(rine_protocol::frame::packet(
        rine_protocol::ids::play::C_SET_ENTITY_LINK,
        |b| {
            b.w_i32(leashee_eid);
            b.w_i32(holder_eid);
        },
    ))
}

/// Checks whether a block state ID is a fence valid for `LeashFenceKnotEntity.survives`.
pub fn is_fence_block(state_id: u16) -> bool {
    let blocks = &rine_data::get().blocks;
    let info = blocks.block_of(state_id);
    let name = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
    name.ends_with("_fence")
}

/// Vanilla `Mob.canBeLeashed`: passive/neutral/mountable/golem/boat entities can be leashed;
/// bosses, villagers, wandering_trader, bats, water animals, and hostile monsters cannot.
#[inline]
pub fn can_be_leashed(ent_name: &str) -> bool {
    !matches!(
        ent_name,
        "ender_dragon" | "wither" | "warden" | "villager" | "wandering_trader" | "bat"
            | "squid" | "glow_squid" | "dolphin" | "cod" | "salmon" | "pufferfish" | "tropical_fish"
            | "tadpole" | "guardian" | "elder_guardian" | "panda" | "turtle" | "ghast" | "blaze"
            | "shulker" | "phantom" | "creaking" | "breeze"
    )
}

/// Manages all active leashes and fence knots across all dimensions.
#[derive(Default)]
pub struct LeashManager {
    links: AHashMap<i32, LeashEntry>,
    knots_by_pos: AHashMap<(DimensionId, BlockPos), i32>,
    knot_pos_by_eid: AHashMap<i32, (DimensionId, BlockPos)>,
}

impl LeashManager {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn is_leashed(&self, eid: i32) -> bool {
        self.links.contains_key(&eid)
    }

    #[inline]
    pub fn holder_of(&self, eid: i32) -> Option<i32> {
        self.links.get(&eid).map(|e| e.target.holder_eid())
    }

    #[inline]
    pub fn entry(&self, eid: i32) -> Option<&LeashEntry> {
        self.links.get(&eid)
    }

    #[inline]
    pub fn knot_at(&self, dim: DimensionId, pos: BlockPos) -> Option<i32> {
        self.knots_by_pos.get(&(dim, pos)).copied()
    }

    /// Registers a `leash_knot` entity at `fence_pos`.
    pub fn register_knot(&mut self, knot_eid: i32, dim: DimensionId, fence_pos: BlockPos) {
        self.knots_by_pos.insert((dim, fence_pos), knot_eid);
        self.knot_pos_by_eid.insert(knot_eid, (dim, fence_pos));
    }

    /// Unregisters a `leash_knot` entity and detaches all entities leashed to it.
    pub fn unregister_knot(&mut self, knot_eid: i32, drop_lead: bool) -> (Vec<i32>, Vec<(i32, Bytes)>) {
        if let Some((dim, pos)) = self.knot_pos_by_eid.remove(&knot_eid) {
            if self.knots_by_pos.get(&(dim, pos)) == Some(&knot_eid) {
                self.knots_by_pos.remove(&(dim, pos));
            }
        }
        let mut detached = Vec::new();
        let mut packets = Vec::new();
        self.links.retain(|&leashee, entry| {
            if entry.target.holder_eid() == knot_eid {
                detached.push(leashee);
                packets.push((leashee, entity_link_frame(leashee, 0)));
                false
            } else {
                true
            }
        });
        let _ = drop_lead;
        (detached, packets)
    }

    /// Attaches `leashee_eid` to `holder_eid` (player, mob, or `happy_ghast`).
    /// Returns the `C_SET_ENTITY_LINK` frame to broadcast.
    pub fn attach_to_entity(
        &mut self,
        leashee_eid: i32,
        dim: DimensionId,
        holder_eid: i32,
        holder_uuid: Option<Uuid>,
        quad: bool,
    ) -> Option<Bytes> {
        if leashee_eid == holder_eid {
            return None;
        }
        self.links.insert(
            leashee_eid,
            LeashEntry {
                dim,
                target: LeashTarget::Entity { holder_eid, holder_uuid },
                quad,
            },
        );
        Some(entity_link_frame(leashee_eid, holder_eid))
    }

    /// Attaches `leashee_eid` to a `leash_knot` at `fence_pos`.
    pub fn attach_to_knot(
        &mut self,
        leashee_eid: i32,
        dim: DimensionId,
        knot_eid: i32,
        fence_pos: BlockPos,
    ) -> Bytes {
        self.register_knot(knot_eid, dim, fence_pos);
        self.links.insert(
            leashee_eid,
            LeashEntry {
                dim,
                target: LeashTarget::Knot { knot_eid, fence_pos },
                quad: false,
            },
        );
        entity_link_frame(leashee_eid, knot_eid)
    }

    /// Transfers all entities currently held by `from_holder_eid` onto `knot_eid` at `fence_pos`.
    /// Returns `(count_transferred, link_packets)`.
    pub fn transfer_holder_to_knot(
        &mut self,
        from_holder_eid: i32,
        dim: DimensionId,
        knot_eid: i32,
        fence_pos: BlockPos,
    ) -> (usize, Vec<(i32, Bytes)>) {
        self.register_knot(knot_eid, dim, fence_pos);
        let mut packets = Vec::new();
        for (&leashee, entry) in &mut self.links {
            if entry.dim == dim && entry.target.holder_eid() == from_holder_eid {
                entry.target = LeashTarget::Knot { knot_eid, fence_pos };
                entry.quad = false;
                packets.push((leashee, entity_link_frame(leashee, knot_eid)));
            }
        }
        (packets.len(), packets)
    }

    /// Detaches `leashee_eid` from its holder. Returns `(was_leashed, unlink_packet, optional_empty_knot_eid)`.
    pub fn detach(&mut self, leashee_eid: i32) -> (bool, Option<Bytes>, Option<i32>) {
        let Some(old) = self.links.remove(&leashee_eid) else {
            return (false, None, None);
        };
        let empty_knot = if let LeashTarget::Knot { knot_eid, .. } = old.target {
            let still_used = self.links.values().any(|e| e.target.holder_eid() == knot_eid);
            if !still_used {
                self.unregister_knot(knot_eid, false);
                Some(knot_eid)
            } else {
                None
            }
        } else {
            None
        };
        (true, Some(entity_link_frame(leashee_eid, 0)), empty_knot)
    }

    /// Encodes the pairing `C_SET_ENTITY_LINK` packet when a viewer starts tracking `leashee_eid`.
    #[inline]
    pub fn pairing_packet(&self, leashee_eid: i32) -> Option<Bytes> {
        let holder = self.holder_of(leashee_eid)?;
        Some(entity_link_frame(leashee_eid, holder))
    }

    /// Ticks all active leashes (`Leashable.tickLeash`):
    /// checks holder presence, fence survival, snap distance (`> 12.0`), and elastic pull (`> 6.0`).
    pub fn tick<P, B>(
        &mut self,
        entity_drops: bool,
        mut pos_lookup: P,
        mut get_block: B,
        out: &mut LeashTickOut,
    ) where
        P: FnMut(i32) -> Option<(DimensionId, [f64; 3], f64)>, // (dim, center_pos, bb_width)
        B: FnMut(DimensionId, BlockPos) -> u16,
    {
        if self.links.is_empty() && self.knot_pos_by_eid.is_empty() {
            return;
        }
        let mut to_break: Vec<(i32, DimensionId, [f64; 3], bool)> = Vec::new();
        for (&leashee_eid, entry) in &self.links {
            let Some((ldim, lpos, lw)) = pos_lookup(leashee_eid) else {
                to_break.push((leashee_eid, entry.dim, [0.0; 3], false));
                continue;
            };
            let holder_eid = entry.target.holder_eid();
            if let LeashTarget::Knot { fence_pos, .. } = entry.target {
                if !is_fence_block(get_block(ldim, fence_pos)) {
                    to_break.push((leashee_eid, ldim, lpos, entity_drops));
                    continue;
                }
            }
            let Some((hdim, hpos, hw)) = pos_lookup(holder_eid) else {
                to_break.push((leashee_eid, ldim, lpos, entity_drops));
                continue;
            };
            if hdim != ldim {
                to_break.push((leashee_eid, ldim, lpos, entity_drops));
                continue;
            }
            let dx = hpos[0] - lpos[0];
            let dy = hpos[1] - lpos[1];
            let dz = hpos[2] - lpos[2];
            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
            if dist > LEASH_SNAP_DIST {
                to_break.push((leashee_eid, ldim, lpos, entity_drops));
                continue;
            }
            let elastic_onset = (LEASH_ELASTIC_DIST - hw - lw).max(1.5);
            if dist > elastic_onset && dist > 1e-4 {
                let stretch = dist - elastic_onset;
                let pull = (stretch * LEASH_STIFFNESS).min(0.6);
                let nx = dx / dist;
                let ny = dy / dist;
                let nz = dz / dist;
                // Vanilla `AXIS_SPECIFIC_ELASTICITY = (0.8, 0.2, 0.8)`
                let dv = [
                    nx * pull * 0.8 * LEASH_SPRING_DAMPENING,
                    ny * pull * (if entry.quad { 0.8 } else { 0.2 }) * LEASH_SPRING_DAMPENING,
                    nz * pull * 0.8 * LEASH_SPRING_DAMPENING,
                ];
                out.impulses.push((leashee_eid, dv));
            }
        }
        for (eid, dim, pos, drop_lead) in to_break {
            let (was, pkt, empty_knot) = self.detach(eid);
            if was {
                out.broken.push((eid, dim, pos, drop_lead));
                if let Some(f) = pkt {
                    out.link_packets.push((eid, f));
                }
                if let Some(keid) = empty_knot {
                    out.empty_knots.push(keid);
                }
            }
        }
    }

    /// Encodes Vanilla 26.3 `leash` NBT tag (`{ UUID: [I; ...] }` or `[x, y, z]` for fence knot).
    pub fn save_entity_leash_nbt(&self, leashee_eid: i32) -> Option<Tag> {
        let entry = self.links.get(&leashee_eid)?;
        match &entry.target {
            LeashTarget::Entity { holder_uuid: Some(u), .. } => {
                let b = u.as_bytes();
                let mut c = Tag::compound();
                c.put(
                    "UUID",
                    Tag::IntArray(vec![
                        i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                        i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                        i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                        i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
                    ]),
                );
                Some(c)
            }
            LeashTarget::Knot { fence_pos, .. } => Some(Tag::IntArray(vec![fence_pos.x, fence_pos.y, fence_pos.z])),
            _ => None,
        }
    }

    /// Decodes Vanilla 26.3 `leash` NBT tag into either a holder UUID or a fence BlockPos.
    pub fn parse_leash_nbt(tag: &Tag) -> Option<Result<Uuid, BlockPos>> {
        match tag {
            Tag::IntArray(arr) if arr.len() == 3 => Some(Err(BlockPos::new(arr[0], arr[1], arr[2]))),
            Tag::Compound(_) => {
                if let Some(Tag::IntArray(arr)) = tag.get("UUID") {
                    if arr.len() == 4 {
                        let mut bytes = [0u8; 16];
                        for (i, &v) in arr.iter().enumerate() {
                            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
                        }
                        return Some(Ok(Uuid::from_bytes(bytes)));
                    }
                }
                None
            }
            _ => None,
        }
    }
}
