//! Vanilla 26.3 structures: templates, processors, placement, Jigsaw assembly,
//! Beardifier terrain adaptation, and all 16 vanilla structure types (52 structures).

pub mod beardifier;
pub mod bundle;
pub mod engine;
pub mod gen;
pub mod geom;
pub mod jigsaw;
pub mod placement;
pub mod template;

impl jigsaw::HeightProvider for crate::overworld::Overworld {
    #[inline]
    fn first_free_height(&self, x: i32, z: i32, hm: crate::feature::heightmap::Kind) -> i32 {
        self.base_height(x, z, hm)
    }
    #[inline]
    fn gen_min_y(&self) -> i32 {
        self.noise_min_y()
    }
    #[inline]
    fn gen_max_y(&self) -> i32 {
        let nh = self.noise_height();
        if nh > 0 {
            self.noise_min_y() + nh - 1
        } else {
            self.min_y() + self.height() - 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bundle::{meta, templates, StructureTemplate};
    use super::geom::{BoundingBox, Mirror, Pos, Rotation};
    use super::template::{
        place_template, processor_list, StructureAccess, StructurePlaceSettings, StructureProcessor,
    };
    use crate::feature::heightmap::Kind as HmKind;
    use crate::random::Legacy;
    use ahash::AHashMap;
    use rine_protocol::nbt::Tag;

    struct MemWorld {
        blocks: AHashMap<Pos, u16>,
        bes: AHashMap<Pos, Tag>,
        entities: Vec<((f64, f64, f64), Tag)>,
        air: u16,
    }

    impl MemWorld {
        fn new() -> Self {
            let air = rine_data::init().blocks.default_state("minecraft:air");
            Self { blocks: AHashMap::new(), bes: AHashMap::new(), entities: Vec::new(), air }
        }
    }

    impl StructureAccess for MemWorld {
        fn world_seed(&self) -> i64 {
            12345
        }
        fn min_y(&self) -> i32 {
            -64
        }
        fn max_y(&self) -> i32 {
            319
        }
        fn get_block(&self, pos: Pos) -> u16 {
            self.blocks.get(&pos).copied().unwrap_or(self.air)
        }
        fn set_block(&mut self, pos: Pos, state: u16) -> bool {
            self.blocks.insert(pos, state);
            true
        }
        fn set_block_entity(&mut self, pos: Pos, nbt: Tag) {
            self.bes.insert(pos, nbt);
        }
        fn add_entity(&mut self, pos: (f64, f64, f64), nbt: Tag) {
            self.entities.push((pos, nbt));
        }
        fn height_at(&self, _kind: HmKind, _x: i32, _z: i32) -> i32 {
            64
        }
    }

    #[test]
    fn all_bundled_templates_and_processors_load() {
        let bank = templates();
        assert_eq!(bank.len(), 1511);
        let m = meta();
        assert_eq!(m.structures.len(), 52);
        assert_eq!(m.structure_sets.len(), 21);
        assert_eq!(m.template_pools.len(), 245);
        assert_eq!(m.processor_lists.len(), 40);
        for (name, v) in &m.processor_lists {
            let compiled = super::template::compile_processor_list(v).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(compiled.len(), processor_list(name).len());
        }
    }

    #[test]
    fn template_nbt_roundtrip_and_placement() {
        let bank = templates();
        let house = bank.get("minecraft:village/plains/houses/plains_small_house_1").expect("plains house");
        let nbt = house.to_nbt();
        let decoded = StructureTemplate::from_nbt(&nbt).expect("decode roundtrip");
        assert_eq!(decoded.size, house.size);
        assert_eq!(decoded.palettes[0].blocks.len(), house.palettes[0].blocks.len());

        let mut world = MemWorld::new();
        let settings = StructurePlaceSettings::default()
            .with_rotation(Rotation::Cw90)
            .with_mirror(Mirror::None)
            .add_processor(StructureProcessor::JigsawReplacement)
            .add_processors(processor_list("minecraft:mossify_10_percent"));
        let mut rng = Legacy::new(42);
        assert!(place_template(house, &mut world, (100, 64, -200), (100, 64, -200), &settings, &mut rng));
        assert!(!world.blocks.is_empty());
        // No raw jigsaw blocks remain after JigsawReplacementProcessor
        let jigsaw_blk = rine_data::get().blocks.block("minecraft:jigsaw").unwrap().id as u16;
        assert!(world.blocks.values().all(|&st| rine_data::get().blocks.state(st).block != jigsaw_blk));

        let _ = BoundingBox::new(0, 0, 0, 15, 15, 15);
    }

    #[test]
    fn jigsaw_assembles_village_ancient_city_trial_chambers_and_abandoned_camp() {
        use super::jigsaw::{
            add_pieces, template_pools, DimensionPadding, HeightProvider, MaxDistance, PoolAliasLookup,
        };
        use super::template::LiquidSettings;
        struct FlatHeights;
        impl HeightProvider for FlatHeights {
            fn first_free_height(&self, _x: i32, _z: i32, _hm: HmKind) -> i32 {
                64
            }
            fn gen_min_y(&self) -> i32 {
                -64
            }
            fn gen_max_y(&self) -> i32 {
                319
            }
        }
        assert!(template_pools().len() >= 245);
        let mut rng = Legacy::new(123456);
        for (pool, start_jigsaw, depth, y, proj, max_d) in [
            ("minecraft:village/plains/town_centers", None, 6, 0, Some(HmKind::WorldSurfaceWg), 80),
            ("minecraft:ancient_city/city_center", Some("minecraft:city_anchor"), 7, -27, None, 116),
            ("minecraft:trial_chambers/chamber/end", None, 20, -20, None, 116),
            ("minecraft:trail_ruins/tower", None, 7, -15, Some(HmKind::WorldSurfaceWg), 80),
            ("minecraft:pillager_outpost/base_plates", None, 7, 0, Some(HmKind::WorldSurfaceWg), 80),
            ("minecraft:abandoned_camp/camp/forest", None, 2, 0, Some(HmKind::WorldSurfaceWg), 32),
        ] {
            let res = add_pieces(
                &FlatHeights,
                pool,
                start_jigsaw,
                depth,
                (0, y, 0),
                pool.contains("village"),
                proj,
                MaxDistance { horizontal: max_d, vertical: max_d },
                &PoolAliasLookup::default(),
                DimensionPadding::default(),
                LiquidSettings::ApplyWaterlogging,
                &mut rng,
            );
            let (_, pieces) = res.unwrap_or_else(|| panic!("jigsaw failed for {pool}"));
            assert!(!pieces.is_empty(), "zero pieces for {pool}");
        }
    }

    #[test]
    fn beardifier_and_placement_state_work() {
        use super::beardifier::{Beardifier, Rigid, TerrainAdjustment};
        use super::placement::PlacementState;
        let b = Beardifier::from_parts(
            vec![Rigid {
                bb: BoundingBox::new(0, 64, 0, 10, 74, 10),
                adjustment: TerrainAdjustment::BeardThin,
                ground_level_delta: 0,
            }],
            Vec::new(),
        );
        assert!(b.sample(5, 62, 5) > 0.0, "beard below ground should add density");
        assert!(b.sample(5, 66, 5) < 0.0, "beard above ground should carve density");
        assert_eq!(b.sample(500, 64, 500), 0.0, "outside affected_box must be 0");

        let ow = crate::Overworld::new(12345);
        let state = PlacementState::for_overworld(&ow);
        assert!(!state.active_sets().is_empty());
        let sh_idx = state.set_index_of("minecraft:strongholds").expect("strongholds set");
        let rings = state.ring_positions(sh_idx).expect("stronghold ring positions");
        assert_eq!(rings.len(), 128, "must generate all 128 strongholds");
    }

    #[test]
    fn all_six_complex_structures_generate_and_place() {
        use super::gen::{end_city, fortress, mansion, mineshaft, monument, stronghold, StructureStart};
        use super::beardifier::TerrainAdjustment;
        use super::placement::DecorationStep;

        let mut rng = Legacy::new(987654321);

        let ec = end_city::generate_end_city((100, 64, 100), Rotation::None, &mut rng);
        assert!(ec.len() >= 4, "end city should have pieces");

        let (ms, _) = mineshaft::generate_mineshaft(4, 4, mineshaft::MineshaftKind::Normal, 63, -64, |_, _| 70, &mut rng);
        assert!(!ms.is_empty(), "mineshaft should have pieces");

        let sh = stronghold::generate_stronghold(12345, 80, -40, 63, -64);
        assert!(sh.len() >= 5, "stronghold should have pieces including portal room");
        assert!(sh.iter().any(|p| matches!(p, super::gen::StructurePiece::Stronghold(sp) if matches!(sp.kind, stronghold::StrongholdKind::PortalRoom))));

        let wm = mansion::generate_woodland_mansion((200, 65, 200), Rotation::Cw90, &mut rng);
        assert!(wm.len() >= 50, "woodland mansion should have many rooms/walls");

        let om = monument::generate_ocean_monument(10, 10, &mut rng);
        assert_eq!(om.len(), 1);

        let nf = fortress::generate_nether_fortress(5, 5, &mut rng);
        assert!(nf.len() >= 5, "nether fortress should have pieces");

        // Place each into MemWorld over its full bounding box and verify blocks/entities/BEs are created.
        for (name, pieces) in [
            ("minecraft:end_city", ec),
            ("minecraft:mineshaft", ms),
            ("minecraft:stronghold", sh),
            ("minecraft:mansion", wm),
            ("minecraft:monument", om),
            ("minecraft:fortress", nf),
        ] {
            let start = StructureStart::from_pieces(
                name.into(),
                DecorationStep::SurfaceStructures,
                TerrainAdjustment::None,
                (0, 0),
                pieces,
            )
            .expect(name);
            let mut world = MemWorld::new();
            let mut prng = Legacy::new(555);
            start.place_in_chunk(&mut world, start.bb, &mut prng);
            assert!(!world.blocks.is_empty(), "{name} placed zero blocks");
        }
    }

    #[test]
    fn feature_pool_element_uses_full_decorator() {
        let blocks = &rine_data::init().blocks;
        let grass = blocks.default_state("minecraft:grass_block");
        let stone = blocks.default_state("minecraft:stone");

        // 1. `minecraft:pile_hay` (village hay pile via BlockPileFeature in Decorator)
        let mut world = MemWorld::new();
        for dx in -4..=4 {
            for dz in -4..=4 {
                world.set_block((dx, 63, dz), grass);
            }
        }
        let elem = super::jigsaw::PoolElement::Feature {
            feature_id: "minecraft:pile_hay".into(),
            projection: super::jigsaw::Projection::Rigid,
        };
        let mut rng = Legacy::new(42);
        let bb = BoundingBox::new(-16, 0, -16, 16, 128, 16);
        assert!(elem.place(&mut world, (0, 64, 0), (0, 64, 0), Rotation::None, bb, &mut rng, super::template::LiquidSettings::ApplyWaterlogging, false));
        let hay = blocks.block("minecraft:hay_block").unwrap().id;
        assert!(world.blocks.values().any(|&st| blocks.block_of(st).id == hay), "Decorator must place hay_block for pile_hay");

        // 2. `minecraft:sculk_patch_ancient_city` (SculkPatchFeature in Decorator)
        let mut world2 = MemWorld::new();
        for dx in -8..=8 {
            for dz in -8..=8 {
                for y in 60..=63 {
                    world2.set_block((dx, y, dz), stone);
                }
            }
        }
        let elem2 = super::jigsaw::PoolElement::Feature {
            feature_id: "minecraft:sculk_patch_ancient_city".into(),
            projection: super::jigsaw::Projection::Rigid,
        };
        assert!(elem2.place(&mut world2, (0, 64, 0), (0, 64, 0), Rotation::None, bb, &mut rng, super::template::LiquidSettings::ApplyWaterlogging, false));
        let sculk = blocks.block("minecraft:sculk").unwrap().id;
        let vein = blocks.block("minecraft:sculk_vein").unwrap().id;
        assert!(
            world2.blocks.values().any(|&st| {
                let id = blocks.block_of(st).id;
                id == sculk || id == vein
            }),
            "Decorator must place sculk/sculk_vein for sculk_patch_ancient_city"
        );
    }
}
