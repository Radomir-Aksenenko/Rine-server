//! Vanilla 26.3 template-based coastal, portal & fossil structures:
//! - `Shipwreck` (`ShipwreckPieces.java` — normal & beached, 20 templates, 3 chest types)
//! - `OceanRuin` (`OceanRuinPieces.java` — cold & warm, large + clusters, chests, drowned, archaeology)
//! - `RuinedPortal` (`RuinedPortalStructure.java` + `RuinedPortalPiece.java` — all 7 variants, 13 templates)
//! - `NetherFossil` (`NetherFossilPieces.java` — 14 templates + 26.3 50% dried_ghast)

use std::sync::Arc;

use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;
use serde_json::Value;

use crate::feature::heightmap::Kind as HmKind;
use crate::random::{Legacy, Rng};

use super::super::bundle;
use super::super::geom::{
    add_pos, template_bounding_box, transform_pos, BoundingBox, Dir, Mirror, Pos, Rotation,
};
use super::super::jigsaw::HeightProvider;
use super::super::template::{
    place_template, BlockEntityModifier, BlockSet, IntRange, PosRuleTest, ProcessorRule, RuleTest,
    StructureAccess, StructurePlaceSettings, StructureProcessor,
};
use super::chest_nbt;

// ---------------------------------------------------------------------------
// 6. Shipwreck
// ---------------------------------------------------------------------------

const SHIPWRECK_BEACHED: [&str; 11] = [
    "minecraft:shipwreck/with_mast",
    "minecraft:shipwreck/sideways_full",
    "minecraft:shipwreck/sideways_fronthalf",
    "minecraft:shipwreck/sideways_backhalf",
    "minecraft:shipwreck/rightsideup_full",
    "minecraft:shipwreck/rightsideup_fronthalf",
    "minecraft:shipwreck/rightsideup_backhalf",
    "minecraft:shipwreck/with_mast_degraded",
    "minecraft:shipwreck/rightsideup_full_degraded",
    "minecraft:shipwreck/rightsideup_fronthalf_degraded",
    "minecraft:shipwreck/rightsideup_backhalf_degraded",
];

const SHIPWRECK_OCEAN: [&str; 20] = [
    "minecraft:shipwreck/with_mast",
    "minecraft:shipwreck/upsidedown_full",
    "minecraft:shipwreck/upsidedown_fronthalf",
    "minecraft:shipwreck/upsidedown_backhalf",
    "minecraft:shipwreck/sideways_full",
    "minecraft:shipwreck/sideways_fronthalf",
    "minecraft:shipwreck/sideways_backhalf",
    "minecraft:shipwreck/rightsideup_full",
    "minecraft:shipwreck/rightsideup_fronthalf",
    "minecraft:shipwreck/rightsideup_backhalf",
    "minecraft:shipwreck/with_mast_degraded",
    "minecraft:shipwreck/upsidedown_full_degraded",
    "minecraft:shipwreck/upsidedown_fronthalf_degraded",
    "minecraft:shipwreck/upsidedown_backhalf_degraded",
    "minecraft:shipwreck/sideways_full_degraded",
    "minecraft:shipwreck/sideways_fronthalf_degraded",
    "minecraft:shipwreck/sideways_backhalf_degraded",
    "minecraft:shipwreck/rightsideup_full_degraded",
    "minecraft:shipwreck/rightsideup_fronthalf_degraded",
    "minecraft:shipwreck/rightsideup_backhalf_degraded",
];

#[derive(Clone, Debug)]
pub struct ShipwreckPiece {
    pub template_id: &'static str,
    pub pos: Pos,
    pub rot: Rotation,
    pub is_beached: bool,
    pub bb: BoundingBox,
}

impl ShipwreckPiece {
    const PIVOT: Pos = (4, 0, 15);

    pub fn generate(cx: i32, cz: i32, is_beached: bool, rng: &mut Legacy) -> Self {
        let rot = Rotation::random(rng);
        let list: &[&'static str] = if is_beached { &SHIPWRECK_BEACHED } else { &SHIPWRECK_OCEAN };
        let template_id = list[rng.next_int_bound(list.len() as i32) as usize];
        let pos = (cx * 16, 90, cz * 16);
        let size = bundle::templates().get(template_id).map_or((16, 12, 28), |t| t.size);
        let bb = template_bounding_box(pos, rot, Self::PIVOT, Mirror::None, size);
        Self { template_id, pos, rot, is_beached, bb }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        let Some(tpl) = bundle::templates().get(self.template_id) else { return };
        let hm = if self.is_beached { HmKind::WorldSurfaceWg } else { HmKind::OceanFloorWg };
        let (sx, sy, sz) = tpl.size;
        let base_area = sx * sz;
        let mut min_y = world.max_y() + 1;
        let mean = if base_area <= 0 {
            world.height_at(hm, self.pos.0, self.pos.2)
        } else {
            let mut sum = 0i64;
            for x in self.pos.0..self.pos.0 + sx {
                for z in self.pos.2..self.pos.2 + sz {
                    let h = world.height_at(hm, x, z);
                    sum += h as i64;
                    min_y = min_y.min(h);
                }
            }
            (sum / base_area as i64) as i32
        };
        let new_y = if self.is_beached {
            min_y - sy / 2 - rng.next_int_bound(3)
        } else {
            mean
        };
        let adj_pos = (self.pos.0, new_y, self.pos.2);
        let settings = StructurePlaceSettings::default()
            .with_rotation(self.rot)
            .with_pivot(Self::PIVOT)
            .with_bounding_box(chunk_bb)
            .add_processor(StructureProcessor::ignore_structure_and_air());
        place_template(tpl, world, adj_pos, adj_pos, &settings, rng);

        // Chest markers
        if let Some(pal) = tpl.palettes.first() {
            for &idx in &pal.data_markers {
                let blk = &pal.blocks[idx];
                let Some(Tag::String(meta)) = blk.nbt.as_ref().and_then(|t| t.get("metadata")) else {
                    continue;
                };
                let table = match meta.as_str() {
                    "map_chest" => "minecraft:chests/shipwreck_map",
                    "treasure_chest" => "minecraft:chests/shipwreck_treasure",
                    "supply_chest" => "minecraft:chests/shipwreck_supply",
                    _ => continue,
                };
                let mp = add_pos(adj_pos, transform_pos(blk.pos, Mirror::None, self.rot, Self::PIVOT));
                let below = (mp.0, mp.1 - 1, mp.2);
                if chunk_bb.is_inside(below) {
                    world.set_block_entity(below, chest_nbt(table, rng.next_long()));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 7. Ocean Ruins (Warm & Cold, cluster + drowned + chests + archaeology)
// ---------------------------------------------------------------------------

const WARM_SMALL: [&str; 8] = [
    "minecraft:underwater_ruin/warm_1", "minecraft:underwater_ruin/warm_2",
    "minecraft:underwater_ruin/warm_3", "minecraft:underwater_ruin/warm_4",
    "minecraft:underwater_ruin/warm_5", "minecraft:underwater_ruin/warm_6",
    "minecraft:underwater_ruin/warm_7", "minecraft:underwater_ruin/warm_8",
];
const WARM_BIG: [&str; 4] = [
    "minecraft:underwater_ruin/big_warm_4", "minecraft:underwater_ruin/big_warm_5",
    "minecraft:underwater_ruin/big_warm_6", "minecraft:underwater_ruin/big_warm_7",
];
const COLD_BRICK: [&str; 8] = [
    "minecraft:underwater_ruin/brick_1", "minecraft:underwater_ruin/brick_2",
    "minecraft:underwater_ruin/brick_3", "minecraft:underwater_ruin/brick_4",
    "minecraft:underwater_ruin/brick_5", "minecraft:underwater_ruin/brick_6",
    "minecraft:underwater_ruin/brick_7", "minecraft:underwater_ruin/brick_8",
];
const COLD_CRACKED: [&str; 8] = [
    "minecraft:underwater_ruin/cracked_1", "minecraft:underwater_ruin/cracked_2",
    "minecraft:underwater_ruin/cracked_3", "minecraft:underwater_ruin/cracked_4",
    "minecraft:underwater_ruin/cracked_5", "minecraft:underwater_ruin/cracked_6",
    "minecraft:underwater_ruin/cracked_7", "minecraft:underwater_ruin/cracked_8",
];
const COLD_MOSSY: [&str; 8] = [
    "minecraft:underwater_ruin/mossy_1", "minecraft:underwater_ruin/mossy_2",
    "minecraft:underwater_ruin/mossy_3", "minecraft:underwater_ruin/mossy_4",
    "minecraft:underwater_ruin/mossy_5", "minecraft:underwater_ruin/mossy_6",
    "minecraft:underwater_ruin/mossy_7", "minecraft:underwater_ruin/mossy_8",
];
const BIG_BRICK: [&str; 4] = [
    "minecraft:underwater_ruin/big_brick_1", "minecraft:underwater_ruin/big_brick_2",
    "minecraft:underwater_ruin/big_brick_3", "minecraft:underwater_ruin/big_brick_8",
];
const BIG_CRACKED: [&str; 4] = [
    "minecraft:underwater_ruin/big_cracked_1", "minecraft:underwater_ruin/big_cracked_2",
    "minecraft:underwater_ruin/big_cracked_3", "minecraft:underwater_ruin/big_cracked_8",
];
const BIG_MOSSY: [&str; 4] = [
    "minecraft:underwater_ruin/big_mossy_1", "minecraft:underwater_ruin/big_mossy_2",
    "minecraft:underwater_ruin/big_mossy_3", "minecraft:underwater_ruin/big_mossy_8",
];

#[derive(Clone, Debug)]
pub struct OceanRuinPiece {
    pub template_id: &'static str,
    pub pos: Pos,
    pub rot: Rotation,
    pub integrity: f32,
    pub warm: bool,
    pub is_large: bool,
    pub bb: BoundingBox,
}

impl OceanRuinPiece {
    pub fn generate(
        cx: i32,
        cz: i32,
        warm: bool,
        large_prob: f32,
        cluster_prob: f32,
        rng: &mut Legacy,
    ) -> Vec<Self> {
        let pos = (cx * 16, 90, cz * 16);
        let rot = Rotation::random(rng);
        let is_large = rng.next_float() <= large_prob;
        let base_int = if is_large { 0.9 } else { 0.8 };
        let mut out = Vec::new();
        Self::push_piece(&mut out, pos, rot, rng, warm, is_large, base_int);
        if is_large && rng.next_float() <= cluster_prob {
            let parent_corner = add_pos(pos, transform_pos((15, 0, 15), Mirror::None, rot, (0, 0, 0)));
            let parent_bb = BoundingBox::from_corners(pos, parent_corner);
            let bl = (pos.0.min(parent_corner.0), pos.1, pos.2.min(parent_corner.2));
            let mut positions = vec![
                (bl.0 - 16 + rand_between(rng, 1, 8), bl.1, bl.2 + 16 + rand_between(rng, 1, 7)),
                (bl.0 - 16 + rand_between(rng, 1, 8), bl.1, bl.2 + rand_between(rng, 1, 7)),
                (bl.0 - 16 + rand_between(rng, 1, 8), bl.1, bl.2 - 16 + rand_between(rng, 4, 8)),
                (bl.0 + rand_between(rng, 1, 7), bl.1, bl.2 + 16 + rand_between(rng, 1, 7)),
                (bl.0 + rand_between(rng, 1, 7), bl.1, bl.2 - 16 + rand_between(rng, 4, 6)),
                (bl.0 + 16 + rand_between(rng, 1, 7), bl.1, bl.2 + 16 + rand_between(rng, 3, 8)),
                (bl.0 + 16 + rand_between(rng, 1, 7), bl.1, bl.2 + rand_between(rng, 1, 7)),
                (bl.0 + 16 + rand_between(rng, 1, 7), bl.1, bl.2 - 16 + rand_between(rng, 4, 8)),
            ];
            let count = rand_between(rng, 4, 8);
            for _ in 0..count {
                if positions.is_empty() {
                    break;
                }
                let idx = rng.next_int_bound(positions.len() as i32) as usize;
                let p = positions.remove(idx);
                let nr = Rotation::random(rng);
                let nc = add_pos(p, transform_pos((5, 0, 6), Mirror::None, nr, (0, 0, 0)));
                if !BoundingBox::from_corners(p, nc).intersects(parent_bb) {
                    Self::push_piece(&mut out, p, nr, rng, warm, false, 0.8);
                }
            }
        }
        out
    }

    fn push_piece(
        out: &mut Vec<Self>,
        pos: Pos,
        rot: Rotation,
        rng: &mut Legacy,
        warm: bool,
        is_large: bool,
        base_int: f32,
    ) {
        if warm {
            let list: &[&'static str] = if is_large { &WARM_BIG } else { &WARM_SMALL };
            let id = list[rng.next_int_bound(list.len() as i32) as usize];
            out.push(Self::make(id, pos, rot, base_int, true, is_large));
        } else {
            let (bricks, cracked, mossy): (&[&'static str], &[&'static str], &[&'static str]) = if is_large {
                (&BIG_BRICK, &BIG_CRACKED, &BIG_MOSSY)
            } else {
                (&COLD_BRICK, &COLD_CRACKED, &COLD_MOSSY)
            };
            let idx = rng.next_int_bound(bricks.len() as i32) as usize;
            out.push(Self::make(bricks[idx], pos, rot, base_int, false, is_large));
            out.push(Self::make(cracked[idx], pos, rot, 0.7, false, is_large));
            out.push(Self::make(mossy[idx], pos, rot, 0.5, false, is_large));
        }
    }

    fn make(id: &'static str, pos: Pos, rot: Rotation, integrity: f32, warm: bool, is_large: bool) -> Self {
        let size = bundle::templates().get(id).map_or((12, 8, 12), |t| t.size);
        let bb = template_bounding_box(pos, rot, (0, 0, 0), Mirror::None, size);
        Self { template_id: id, pos, rot, integrity, warm, is_large, bb }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        let Some(tpl) = bundle::templates().get(self.template_id) else { return };
        let b = &rine_data::get().blocks;
        let h = world.height_at(HmKind::OceanFloorWg, self.pos.0, self.pos.2);
        let base_pos = (self.pos.0, h, self.pos.2);
        let corner = add_pos(
            base_pos,
            transform_pos((tpl.size.0 - 1, 0, tpl.size.2 - 1), Mirror::None, self.rot, (0, 0, 0)),
        );
        let adj_y = Self::find_floor_y(world, base_pos, corner);
        let adj_pos = (base_pos.0, adj_y, base_pos.2);

        let (src_blk, dst_st, arch_loot) = if self.warm {
            (
                b.block("minecraft:sand").map_or(0, |bi| bi.id as u16),
                b.default_state("minecraft:suspicious_sand"),
                "minecraft:archaeology/ocean_ruin_warm",
            )
        } else {
            (
                b.block("minecraft:gravel").map_or(0, |bi| bi.id as u16),
                b.default_state("minecraft:suspicious_gravel"),
                "minecraft:archaeology/ocean_ruin_cold",
            )
        };
        let archy = StructureProcessor::Capped {
            delegate: Box::new(StructureProcessor::Rule(Arc::from(vec![ProcessorRule {
                input: RuleTest::BlockMatch(src_blk),
                location: RuleTest::AlwaysTrue,
                position: PosRuleTest::AlwaysTrue,
                output_state: dst_st,
                be_modifier: BlockEntityModifier::AppendLoot(arch_loot.into()),
            }]))),
            limit: IntRange::Constant(5),
        };
        let settings = StructurePlaceSettings::default()
            .with_rotation(self.rot)
            .with_bounding_box(chunk_bb)
            .add_processor(StructureProcessor::BlockRot { rottable: None, integrity: self.integrity })
            .add_processor(StructureProcessor::ignore_structure_and_air())
            .add_processor(archy);
        place_template(tpl, world, adj_pos, adj_pos, &settings, rng);

        if let Some(pal) = tpl.palettes.first() {
            let water = b.default_state("minecraft:water");
            let air = b.default_state("minecraft:air");
            let chest = b.default_state("minecraft:chest");
            let chest_wet = b.with_prop(chest, "waterlogged", "true").unwrap_or(chest);
            for &idx in &pal.data_markers {
                let blk = &pal.blocks[idx];
                let Some(Tag::String(meta)) = blk.nbt.as_ref().and_then(|t| t.get("metadata")) else {
                    continue;
                };
                let mp = add_pos(adj_pos, transform_pos(blk.pos, Mirror::None, self.rot, (0, 0, 0)));
                if !chunk_bb.is_inside(mp) {
                    continue;
                }
                if meta == "chest" {
                    let is_water = b.has(world.get_block(mp), flag::WATER);
                    world.set_block(mp, if is_water { chest_wet } else { chest });
                    let loot = if self.is_large {
                        "minecraft:chests/underwater_ruin_big"
                    } else {
                        "minecraft:chests/underwater_ruin_small"
                    };
                    world.set_block_entity(mp, chest_nbt(loot, rng.next_long()));
                } else if meta == "drowned" {
                    world.set_block(mp, if mp.1 > world.sea_level() { air } else { water });
                    let tag = Tag::compound()
                        .with("id", Tag::String("minecraft:drowned".into()))
                        .with("PersistenceRequired", Tag::Byte(1));
                    world.add_entity((mp.0 as f64 + 0.5, mp.1 as f64, mp.2 as f64 + 0.5), tag);
                }
            }
        }
    }

    fn find_floor_y(world: &dyn StructureAccess, pos: Pos, corner: Pos) -> i32 {
        let b = &rine_data::get().blocks;
        let ice_set = BlockSet::from_tag("minecraft:ice");
        let min_y_lim = world.min_y() + 1;
        let top_y = pos.1 - 1;
        let mut min_y = 512;
        let mut area = 0;
        let (x0, x1) = (pos.0.min(corner.0), pos.0.max(corner.0));
        let (z0, z1) = (pos.2.min(corner.2), pos.2.max(corner.2));
        for x in x0..=x1 {
            for z in z0..=z1 {
                // Use immutable pre-structure `OceanFloorWg` so stacked cold-ruin layers
                // (`brick`/`cracked`/`mossy`) and multi-chunk placements compute identical `adj_y`
                // and never place stone bricks on top of previously spawned drowned.
                let wg_floor = world.height_at(HmKind::OceanFloorWg, x, z) - 1;
                let mut fy = wg_floor.min(pos.1 - 1);
                while fy > min_y_lim {
                    let st = world.get_block((x, fy, z));
                    if b.is_air(st) || b.has(st, flag::WATER) || ice_set.contains_state(st) {
                        fy -= 1;
                    } else {
                        break;
                    }
                }
                min_y = min_y.min(fy);
                if fy < top_y - 2 {
                    area += 1;
                }
            }
        }
        let width = (pos.0 - corner.0).abs();
        if top_y - min_y > 2 && area > width - 2 { min_y + 1 } else { pos.1 }
    }
}

// ---------------------------------------------------------------------------
// 8. Ruined Portal (all 7 biome/dimension variants, 13 templates)
// ---------------------------------------------------------------------------

const PORTALS: [&str; 10] = [
    "minecraft:ruined_portal/portal_1", "minecraft:ruined_portal/portal_2",
    "minecraft:ruined_portal/portal_3", "minecraft:ruined_portal/portal_4",
    "minecraft:ruined_portal/portal_5", "minecraft:ruined_portal/portal_6",
    "minecraft:ruined_portal/portal_7", "minecraft:ruined_portal/portal_8",
    "minecraft:ruined_portal/portal_9", "minecraft:ruined_portal/portal_10",
];
const GIANT_PORTALS: [&str; 3] = [
    "minecraft:ruined_portal/giant_portal_1",
    "minecraft:ruined_portal/giant_portal_2",
    "minecraft:ruined_portal/giant_portal_3",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalPlacement {
    OnLandSurface,
    PartlyBuried,
    OnOceanFloor,
    InMountain,
    Underground,
    InNether,
}

impl VerticalPlacement {
    fn from_name(s: &str) -> Self {
        match s {
            "partly_buried" => Self::PartlyBuried,
            "on_ocean_floor" => Self::OnOceanFloor,
            "in_mountain" => Self::InMountain,
            "underground" => Self::Underground,
            "in_nether" => Self::InNether,
            _ => Self::OnLandSurface,
        }
    }
    fn heightmap(self) -> HmKind {
        if self == Self::OnOceanFloor { HmKind::OceanFloorWg } else { HmKind::WorldSurfaceWg }
    }
}

#[derive(Clone, Debug)]
pub struct RuinedPortalPiece {
    pub template_id: &'static str,
    pub pos: Pos,
    pub rot: Rotation,
    pub mirror: Mirror,
    pub pivot: Pos,
    pub placement: VerticalPlacement,
    pub cold: bool,
    pub mossiness: f32,
    pub air_pocket: bool,
    pub overgrown: bool,
    pub vines: bool,
    pub replace_blackstone: bool,
    pub bb: BoundingBox,
}

impl RuinedPortalPiece {
    pub fn generate(
        cx: i32,
        cz: i32,
        cfg: &Value,
        heights: &dyn HeightProvider,
        cold_at: impl FnOnce(Pos) -> bool,
        rng: &mut Legacy,
    ) -> Option<Self> {
        let setups = cfg["setups"].as_array()?;
        let setup = if setups.len() > 1 {
            let total: f32 = setups.iter().map(|s| s["weight"].as_f64().unwrap_or(1.0) as f32).sum();
            let mut pick = rng.next_float();
            let mut chosen = &setups[0];
            for s in setups {
                pick -= (s["weight"].as_f64().unwrap_or(1.0) as f32) / total;
                if pick < 0.0 {
                    chosen = s;
                    break;
                }
            }
            chosen
        } else {
            &setups[0]
        };
        let placement = VerticalPlacement::from_name(setup["placement"].as_str().unwrap_or("on_land_surface"));
        let ap_prob = setup["air_pocket_probability"].as_f64().unwrap_or(0.5) as f32;
        let air_pocket = ap_prob != 0.0 && (ap_prob == 1.0 || rng.next_float() < ap_prob);
        let template_id = if rng.next_float() < 0.05 {
            GIANT_PORTALS[rng.next_int_bound(GIANT_PORTALS.len() as i32) as usize]
        } else {
            PORTALS[rng.next_int_bound(PORTALS.len() as i32) as usize]
        };
        let tpl = bundle::templates().get(template_id)?;
        let rot = Rotation::random(rng);
        let mirror = if rng.next_float() < 0.5 { Mirror::None } else { Mirror::FrontBack };
        let pivot = (tpl.size.0 / 2, 0, tpl.size.2 / 2);
        let base_pos = (cx * 16, 0, cz * 16);
        let raw_bb = template_bounding_box(base_pos, rot, pivot, mirror, tpl.size);
        let center = raw_bb.center();
        let surface_y = heights.first_free_height(center.0, center.2, placement.heightmap()) - 1;
        let min_y = heights.gen_min_y() + 15;
        let y_span = raw_bb.y_span();
        let new_y = match placement {
            VerticalPlacement::InNether => {
                if air_pocket {
                    rand_between(rng, 32, 100)
                } else if rng.next_float() < 0.5 {
                    rand_between(rng, 27, 29)
                } else {
                    rand_between(rng, 29, 100)
                }
            }
            VerticalPlacement::InMountain => {
                let max_y = surface_y - y_span;
                if 70 < max_y { rand_between(rng, 70, max_y) } else { max_y }
            }
            VerticalPlacement::Underground => {
                let max_y = surface_y - y_span;
                if min_y < max_y { rand_between(rng, min_y, max_y) } else { max_y }
            }
            VerticalPlacement::PartlyBuried => surface_y - y_span + rand_between(rng, 2, 8),
            VerticalPlacement::OnLandSurface | VerticalPlacement::OnOceanFloor => surface_y,
        };
        // Corner height projection matching `RuinedPortalStructure.findSuitableY`
        let hm = placement.heightmap();
        let ch = [
            heights.first_free_height(raw_bb.min_x, raw_bb.min_z, hm) - 1,
            heights.first_free_height(raw_bb.max_x, raw_bb.min_z, hm) - 1,
            heights.first_free_height(raw_bb.min_x, raw_bb.max_z, hm) - 1,
            heights.first_free_height(raw_bb.max_x, raw_bb.max_z, hm) - 1,
        ];
        let mut sorted = ch;
        sorted.sort_unstable();
        // 3rd highest corner (at least 3 corners on solid ground)
        let projected_y = new_y.min(sorted[1]).max(min_y);
        let origin = (base_pos.0, projected_y, base_pos.2);
        let bb = template_bounding_box(origin, rot, pivot, mirror, tpl.size);
        let cold = setup["can_be_cold"].as_bool().unwrap_or(false) && cold_at(origin);
        Some(Self {
            template_id,
            pos: origin,
            rot,
            mirror,
            pivot,
            placement,
            cold,
            mossiness: setup["mossiness"].as_f64().unwrap_or(0.2) as f32,
            air_pocket,
            overgrown: setup["overgrown"].as_bool().unwrap_or(false),
            vines: setup["vines"].as_bool().unwrap_or(false),
            replace_blackstone: setup["replace_with_blackstone"].as_bool().unwrap_or(false),
            bb,
        })
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        if !chunk_bb.is_inside(self.bb.center()) {
            return;
        }
        let Some(tpl) = bundle::templates().get(self.template_id) else { return };
        let b = &rine_data::get().blocks;
        let air = b.default_state("minecraft:air");
        let netherrack = b.default_state("minecraft:netherrack");
        let magma = b.default_state("minecraft:magma_block");
        let gold_blk = b.block("minecraft:gold_block").map_or(0, |bi| bi.id as u16);
        let lava_blk = b.block("minecraft:lava").map_or(0, |bi| bi.id as u16);
        let nr_blk = b.block("minecraft:netherrack").map_or(0, |bi| bi.id as u16);
        let obs_blk = b.block("minecraft:obsidian").map_or(0, |bi| bi.id as u16);
        let protected = BlockSet::from_tag("minecraft:features_cannot_replace");

        let mut rules = vec![
            ProcessorRule {
                input: RuleTest::RandomBlockMatch { block: gold_blk, probability: 0.3 },
                location: RuleTest::AlwaysTrue,
                position: PosRuleTest::AlwaysTrue,
                output_state: air,
                be_modifier: BlockEntityModifier::Passthrough,
            },
            if self.placement == VerticalPlacement::OnOceanFloor {
                ProcessorRule {
                    input: RuleTest::BlockMatch(lava_blk),
                    location: RuleTest::AlwaysTrue,
                    position: PosRuleTest::AlwaysTrue,
                    output_state: magma,
                    be_modifier: BlockEntityModifier::Passthrough,
                }
            } else if self.cold {
                ProcessorRule {
                    input: RuleTest::BlockMatch(lava_blk),
                    location: RuleTest::AlwaysTrue,
                    position: PosRuleTest::AlwaysTrue,
                    output_state: netherrack,
                    be_modifier: BlockEntityModifier::Passthrough,
                }
            } else {
                ProcessorRule {
                    input: RuleTest::RandomBlockMatch { block: lava_blk, probability: 0.2 },
                    location: RuleTest::AlwaysTrue,
                    position: PosRuleTest::AlwaysTrue,
                    output_state: magma,
                    be_modifier: BlockEntityModifier::Passthrough,
                }
            },
        ];
        if !self.cold {
            rules.push(ProcessorRule {
                input: RuleTest::RandomBlockMatch { block: nr_blk, probability: 0.07 },
                location: RuleTest::AlwaysTrue,
                position: PosRuleTest::AlwaysTrue,
                output_state: magma,
                be_modifier: BlockEntityModifier::Passthrough,
            });
        }
        let mut full_bb = chunk_bb;
        full_bb.encapsulate(self.bb);
        let mut settings = StructurePlaceSettings::default()
            .with_rotation(self.rot)
            .with_mirror(self.mirror)
            .with_pivot(self.pivot)
            .with_bounding_box(full_bb)
            .add_processor(if self.air_pocket {
                StructureProcessor::ignore_structure_blocks()
            } else {
                StructureProcessor::ignore_structure_and_air()
            })
            .add_processor(StructureProcessor::Rule(Arc::from(rules)))
            .add_processor(StructureProcessor::BlockAge { mossiness: self.mossiness })
            .add_processor(StructureProcessor::ProtectedBlocks(protected.clone()))
            .add_processor(StructureProcessor::LavaSubmerged);
        if self.replace_blackstone {
            settings.processors.push(StructureProcessor::BlackstoneReplace);
        }
        place_template(tpl, world, self.pos, self.pos, &settings, rng);

        // Spread netherrack & magma around base (`spreadNetherrack`)
        let can_replace = |st: u16| -> bool {
            let blk = b.state(st).block;
            !b.is_air(st)
                && blk != obs_blk
                && !protected.contains_block(blk)
                && (self.placement == VerticalPlacement::InNether || blk != lava_blk)
        };
        let place_nr = |world: &mut dyn StructureAccess, rng: &mut Legacy, p: Pos| {
            if can_replace(world.get_block(p)) {
                world.set_block(p, if !self.cold && rng.next_float() < 0.07 { magma } else { netherrack });
            }
        };
        let drip = |world: &mut dyn StructureAccess, rng: &mut Legacy, mut p: Pos| {
            place_nr(world, rng, p);
            let mut cap = 8;
            while cap > 0 && rng.next_float() < 0.5 {
                p.1 -= 1;
                cap -= 1;
                place_nr(world, rng, p);
            }
        };
        let follow = matches!(self.placement, VerticalPlacement::OnLandSurface | VerticalPlacement::OnOceanFloor);
        let center = self.bb.center();
        const PROBS: [f32; 14] = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.9, 0.9, 0.8, 0.7, 0.6, 0.4, 0.2];
        let avg_w = (self.bb.x_span() + self.bb.z_span()) / 2;
        let dist_adj = rng.next_int_bound((8 - avg_w / 2).max(1));
        let jleaves = b
            .parse_state("minecraft:jungle_leaves[persistent=true]")
            .unwrap_or_else(|| b.default_state("minecraft:jungle_leaves"));
        for x in (center.0 - 14)..=(center.0 + 14) {
            for z in (center.2 - 14)..=(center.2 + 14) {
                let d = (x - center.0).abs() + (z - center.2).abs();
                let ad = (d + dist_adj).max(0) as usize;
                if ad < PROBS.len() && rng.next_double() < PROBS[ad] as f64 {
                    let sy = world.height_at(self.placement.heightmap(), x, z) - 1;
                    let y = if follow { sy } else { self.bb.min_y.min(sy) };
                    if (y - self.bb.min_y).abs() <= 3 && can_replace(world.get_block((x, y, z))) {
                        place_nr(world, rng, (x, y, z));
                        if self.overgrown && rng.next_float() < 0.5 && b.is_air(world.get_block((x, y + 1, z))) {
                            world.set_block((x, y + 1, z), jleaves);
                        }
                        drip(world, rng, (x, y - 1, z));
                    }
                }
            }
        }
        // Drip columns below portal
        for x in (self.bb.min_x + 1)..self.bb.max_x {
            for z in (self.bb.min_z + 1)..self.bb.max_z {
                if b.state(world.get_block((x, self.bb.min_y, z))).block == nr_blk {
                    drip(world, rng, (x, self.bb.min_y - 1, z));
                }
            }
        }
        // Vines & overgrown leaves
        if self.vines || self.overgrown {
            let vine_blk = b.block("minecraft:vine").map_or(u16::MAX, |bi| bi.id as u16);
            let vine_base = b.default_state("minecraft:vine");
            for x in self.bb.min_x..=self.bb.max_x {
                for y in self.bb.min_y..=self.bb.max_y {
                    for z in self.bb.min_z..=self.bb.max_z {
                        let st = world.get_block((x, y, z));
                        if self.vines && !b.is_air(st) && b.state(st).block != vine_blk {
                            let dir = Dir::random_horizontal(rng);
                            let np = dir.offset((x, y, z), 1);
                            if b.is_air(world.get_block(np)) && b.has(st, flag::FULL_CUBE) {
                                if let Some(vs) = b.with_prop(vine_base, dir.opposite().as_name(), "true") {
                                    world.set_block(np, vs);
                                }
                            }
                        }
                        if self.overgrown
                            && rng.next_float() < 0.5
                            && b.state(st).block == nr_blk
                            && b.is_air(world.get_block((x, y + 1, z)))
                        {
                            world.set_block((x, y + 1, z), jleaves);
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 9. Nether Fossil (14 templates + 26.3 dried_ghast)
// ---------------------------------------------------------------------------

const NETHER_FOSSILS: [&str; 14] = [
    "minecraft:nether_fossils/fossil_1", "minecraft:nether_fossils/fossil_2",
    "minecraft:nether_fossils/fossil_3", "minecraft:nether_fossils/fossil_4",
    "minecraft:nether_fossils/fossil_5", "minecraft:nether_fossils/fossil_6",
    "minecraft:nether_fossils/fossil_7", "minecraft:nether_fossils/fossil_8",
    "minecraft:nether_fossils/fossil_9", "minecraft:nether_fossils/fossil_10",
    "minecraft:nether_fossils/fossil_11", "minecraft:nether_fossils/fossil_12",
    "minecraft:nether_fossils/fossil_13", "minecraft:nether_fossils/fossil_14",
];

#[derive(Clone, Debug)]
pub struct NetherFossilPiece {
    pub template_id: &'static str,
    pub pos: Pos,
    pub rot: Rotation,
    pub bb: BoundingBox,
}

impl NetherFossilPiece {
    pub fn generate(pos: Pos, rng: &mut Legacy) -> Self {
        let rot = Rotation::random(rng);
        let template_id = NETHER_FOSSILS[rng.next_int_bound(NETHER_FOSSILS.len() as i32) as usize];
        let size = bundle::templates().get(template_id).map_or((8, 8, 8), |t| t.size);
        let bb = template_bounding_box(pos, rot, (0, 0, 0), Mirror::None, size);
        Self { template_id, pos, rot, bb }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        let Some(tpl) = bundle::templates().get(self.template_id) else { return };
        let mut full_bb = chunk_bb;
        full_bb.encapsulate(self.bb);
        let settings = StructurePlaceSettings::default()
            .with_rotation(self.rot)
            .with_bounding_box(full_bb)
            .add_processor(StructureProcessor::ignore_structure_and_air());
        place_template(tpl, world, self.pos, self.pos, &settings, rng);

        // Vanilla 26.3: 50% chance to place a dried_ghast
        let center = self.bb.center();
        let mut prng = Legacy::new(world.world_seed()).fork_positional().at(center.0, center.1, center.2);
        if prng.next_float() < 0.5 {
            let x = self.bb.min_x + prng.next_int_bound(self.bb.x_span().max(1));
            let y = self.bb.min_y;
            let z = self.bb.min_z + prng.next_int_bound(self.bb.z_span().max(1));
            let b = &rine_data::get().blocks;
            if b.is_air(world.get_block((x, y, z))) && chunk_bb.is_inside((x, y, z)) {
                let dg = b.default_state("minecraft:dried_ghast");
                let r = Rotation::random(&mut prng);
                world.set_block((x, y, z), b.rotate_state(dg, r.as_u8()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahash::AHashMap;

    struct SlopedOceanWorld {
        blocks: AHashMap<Pos, u16>,
        entities: Vec<((f64, f64, f64), Tag)>,
        water: u16,
        stone: u16,
    }

    impl SlopedOceanWorld {
        fn floor_y_at(x: i32) -> i32 {
            // Sloped seabed: y=45 at x=0, drops to y=39 for x>=3
            if x <= 0 { 45 } else { (45 - x * 2).max(39) }
        }
    }

    impl StructureAccess for SlopedOceanWorld {
        fn world_seed(&self) -> i64 { 12345 }
        fn min_y(&self) -> i32 { -64 }
        fn max_y(&self) -> i32 { 319 }
        fn get_block(&self, pos: Pos) -> u16 {
            if let Some(&st) = self.blocks.get(&pos) {
                return st;
            }
            if pos.1 <= Self::floor_y_at(pos.0) {
                self.stone
            } else if pos.1 <= 62 {
                self.water
            } else {
                0
            }
        }
        fn set_block(&mut self, pos: Pos, state: u16) -> bool {
            self.blocks.insert(pos, state);
            true
        }
        fn set_block_entity(&mut self, _pos: Pos, _nbt: Tag) {}
        fn add_entity(&mut self, pos: (f64, f64, f64), nbt: Tag) {
            self.entities.push((pos, nbt));
        }
        fn height_at(&self, _kind: HmKind, x: i32, _z: i32) -> i32 {
            Self::floor_y_at(x) + 1
        }
    }

    #[test]
    fn cold_ocean_ruin_layers_share_floor_y_and_keep_drowned_in_water() {
        let d = rine_data::init();
        let b = &d.blocks;
        let mut w = SlopedOceanWorld {
            blocks: AHashMap::new(),
            entities: Vec::new(),
            water: b.default_state("minecraft:water"),
            stone: b.default_state("minecraft:stone"),
        };
        let pos = (0, 90, 0);
        let rot = Rotation::None;
        let brick = OceanRuinPiece::make(BIG_BRICK[0], pos, rot, 0.9, false, true);
        let cracked = OceanRuinPiece::make(BIG_CRACKED[0], pos, rot, 0.7, false, true);
        let mossy = OceanRuinPiece::make(BIG_MOSSY[0], pos, rot, 0.5, false, true);

        let full_bb = BoundingBox::new(-32, -64, -32, 32, 319, 32);
        let mut rng = Legacy::new(42);
        brick.place(&mut w, full_bb, &mut rng);

        // After brick places stone bricks on the sloped seabed, find_floor_y must still return the exact same adj_y!
        let tpl = bundle::templates().get(BIG_BRICK[0]).unwrap();
        let h = w.height_at(HmKind::OceanFloorWg, pos.0, pos.2);
        let base_pos = (pos.0, h, pos.2);
        let corner = add_pos(base_pos, transform_pos((tpl.size.0 - 1, 0, tpl.size.2 - 1), Mirror::None, rot, (0, 0, 0)));
        assert_eq!(OceanRuinPiece::find_floor_y(&w, base_pos, corner), 40, "cracked/mossy must compute same lowered floor_y as brick");

        cracked.place(&mut w, full_bb, &mut rng);
        mossy.place(&mut w, full_bb, &mut rng);

        assert!(!w.entities.is_empty(), "big cold ocean ruin should spawn at least one drowned");
        for &((ex, ey, ez), _) in &w.entities {
            let st = w.get_block((ex.floor() as i32, ey.floor() as i32, ez.floor() as i32));
            assert!(b.has(st, flag::WATER) && b.has(st, flag::NO_COLLISION), "drowned spawn block must stay water, not solid stone bricks");
        }
    }
}

#[inline]
fn rand_between(rng: &mut Legacy, lo: i32, hi: i32) -> i32 {
    if hi <= lo { lo } else { lo + rng.next_int_bound(hi - lo + 1) }
}
