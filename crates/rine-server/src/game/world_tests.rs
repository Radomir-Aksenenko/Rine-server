use super::*;
use rine_world::MIN_Y;

fn load(w: &mut World, pos: ChunkPos) {
    w.request(pos);
    while !w.chunks.contains_key(&pos) {
        w.collect_loaded(0);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// A chunk equal to what is on disk is clean, so a save writes only edited chunks
/// (`save-all` used to rewrite every loaded chunk on the game thread).
#[test]
fn only_edited_chunks_are_saved() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-save-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let stone = rine_data::get().blocks.parse_state("minecraft:stone").expect("stone");
    let (a, b) = (ChunkPos::new(40, 40), ChunkPos::new(41, 40));
    let p = BlockPos::new(a.x * 16 + 3, 250, a.z * 16 + 5);
    {
        let mut w = World::new(1, &dir_s, false);
        load(&mut w, a);
        load(&mut w, b);
        // generated chunks are handed off to IO_SAVE_POOL and come back clean
        assert!(!w.chunks[&a].chunk.dirty && !w.chunks[&b].chunk.dirty);
        while !w.saving.lock().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(w.store.load(b).is_some());
        w.set_block(p, stone);
        assert!(w.chunks[&a].chunk.dirty && !w.chunks[&b].chunk.dirty);
        w.save_all();
        assert!(!w.chunks[&a].chunk.dirty);
        w.save_all_blocking();
    }
    let mut w = World::new(1, &dir_s, false);
    load(&mut w, a);
    assert!(!w.chunks[&a].chunk.dirty, "a loaded chunk is clean");
    assert_eq!(w.get_block(p.x, p.y, p.z), stone, "the edit reached the disk");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Snapshots queued while a write runs end with the newest one on disk.
#[test]
fn newest_queued_snapshot_lands() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-saveq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let w = World::new(1, &dir.to_string_lossy(), false);
    let pos = ChunkPos::new(-7, 3);
    for i in 1..=50u16 {
        let mut c = Chunk::new(pos);
        c.set(0, 0, 0, i);
        w.queue_save(Arc::new(PendingChunkSave {
            chunk: c,
            containers: crate::game::blockinv::ChunkContainerSnap::default(),
        }));
    }
    while !w.saving.lock().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(w.store.load(pos).expect("saved").get(0, 0, 0), 50);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cross_chunk_relight_updates_neighbor_chunk() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-relight-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = World::new(1, &dir.to_string_lossy(), false);
    let c00 = ChunkPos::new(0, 0);
    let c10 = ChunkPos::new(1, 0);
    load(&mut w, c00);
    load(&mut w, c10);

    let glow = rine_data::get().blocks.default_state("minecraft:glowstone");
    w.set_block(BlockPos::new(15, 70, 8), glow);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let _ = w.drain_changes();
        if !w.relight.is_empty() || !w.light_jobs.is_empty() {
            assert!(std::time::Instant::now() < deadline, "relight timed out");
            std::thread::sleep(std::time::Duration::from_millis(2));
        } else {
            break;
        }
    }
    let sy = ((70 - MIN_Y) >> 4) as usize;
    let ly = ((70 - MIN_Y) & 15) as usize;
    let bl = w.chunks[&c10].chunk.sections[sy].block_light.as_ref().expect("neighbor (1,0) receives block light");
    let cell = (ly << 8) | (8 << 4);
    assert_eq!(bl[cell >> 1] & 15, 14);

    w.set_block(BlockPos::new(15, 70, 8), 0);
    let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let _ = w.drain_changes();
        if !w.relight.is_empty() || !w.light_jobs.is_empty() {
            assert!(std::time::Instant::now() < deadline2, "clear relight timed out");
            std::thread::sleep(std::time::Duration::from_millis(2));
        } else {
            break;
        }
    }
    let cleared = w.chunks[&c10].chunk.sections[sy]
        .block_light
        .as_ref()
        .map_or(0, |arr| arr[cell >> 1] & 15);
    assert!(cleared < 14, "removing glowstone clears neighbor light (got {cleared})");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn anvil_entity_chunk_round_trip_and_clear() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-ent-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let cp = ChunkPos::new(1, -2);
    let base_pos = [cp.x as f64 * 16.0 + 4.5, 70.0, cp.z as f64 * 16.0 + 8.5];

    let data = rine_data::get();
    let zombie_ty = data.entities.id("zombie").unwrap() as u16;
    let item_ty = super::super::entity_data::ids().item;
    let orb_ty = super::super::entity_data::ids().experience_orb;
    let arrow_ty = super::super::entity_data::ids().arrow;
    let diamond_id = data.items.by_name("diamond").unwrap().id;

    // 1. Save zombie (hp 11.5, baby), item stack (diamond x3), XP orb (val 17), and stuck arrow
    {
        let mut w = World::new(7, &dir_s, false);
        load(&mut w, cp);
        let mut ents = super::super::entity::Entities::default();
        let mut meta: AHashMap<i32, super::super::cmd::EntMeta> = AHashMap::new();
        let mut next_eid = 100;

        let mut z = super::super::entity::Ent::new(
            next_eid,
            uuid::Uuid::new_v4(),
            zombie_ty,
            super::super::entity_data::other_kind(zombie_ty),
            base_pos,
            [0.0; 3],
        );
        next_eid += 1;
        if let super::super::entity::Kind::Mob(m) = &mut z.kind {
            m.health = 11.5;
            m.is_baby = true;
            m.persistence_required = true;
        }
        let z_uuid = z.uuid;
        ents.spawn(z);

        let it = super::super::entity::Ent::new(
            next_eid,
            uuid::Uuid::new_v4(),
            item_ty,
            super::super::entity::Kind::Item { stack: crate::stack::Stack::new(diamond_id, 3), pickup_delay: 5, health: 5 },
            [base_pos[0] + 1.0, base_pos[1], base_pos[2]],
            [0.0; 3],
        );
        next_eid += 1;
        ents.spawn(it);

        let orb = super::super::entity::Ent::new(
            next_eid,
            uuid::Uuid::new_v4(),
            orb_ty,
            super::super::entity::Kind::XpOrb { value: 17, count: 2 },
            [base_pos[0] + 2.0, base_pos[1], base_pos[2]],
            [0.0; 3],
        );
        next_eid += 1;
        ents.spawn(orb);

        let arr = super::super::entity::Ent::new(
            next_eid,
            uuid::Uuid::new_v4(),
            arrow_ty,
            super::super::entity::Kind::Arrow { kind: super::super::projectile::ArrowKind::Normal, owner_eid: 0, damage: 2.5, in_ground: true, in_ground_time: 12, pickup: 1, crit: true },
            [base_pos[0] + 3.0, base_pos[1], base_pos[2]],
            [0.0; 3],
        );
        ents.spawn(arr);

        for (c, tags) in super::super::entity_data::snapshot_chunk_entities(&ents, &meta, [cp]) {
            w.queue_entity_save(c, tags);
        }
        w.save_all_blocking();

        // Verify .mca exists under vanilla 26.3 entities directory
        let mca = dir.join("dimensions").join("minecraft").join("overworld").join("entities").join("r.0.-1.mca");
        assert!(mca.is_file(), "expected entity region file at {}", mca.display());

        // 2. Restart fresh World and reload chunk -> verify all 4 entities restored with exact state
        let mut w2 = World::new(7, &dir_s, false);
        load(&mut w2, cp);
        let mut ents2 = super::super::entity::Entities::default();
        let mut next_eid2 = 500;
        w2.apply_loaded_entities(&mut ents2, &mut next_eid2, &mut meta, false, 7);
        assert_eq!(ents2.list.len(), 4);

        let z2 = ents2.list.iter().find(|e| e.uuid == z_uuid).expect("zombie restored");
        assert!(matches!(&z2.kind, super::super::entity::Kind::Mob(m) if (m.health - 11.5).abs() < 1e-4 && m.is_baby && m.persistence_required));
        assert!(ents2.list.iter().any(|e| matches!(&e.kind, super::super::entity::Kind::Item { stack, pickup_delay: 5, .. } if stack.item == diamond_id && stack.count == 3)));
        assert!(ents2.list.iter().any(|e| matches!(&e.kind, super::super::entity::Kind::XpOrb { value: 17, count: 2 })));
        assert!(ents2.list.iter().any(|e| matches!(&e.kind, super::super::entity::Kind::Arrow { in_ground: true, pickup: 1, crit: true, .. })));

        // 3. Unload/clear all entities and save -> next reload should have 0 entities
        let batches = super::super::entity_data::unload_chunk_entities(&mut ents2, &meta, &[cp]);
        assert!(ents2.list.iter().all(|e| e.removed));
        assert_eq!(batches[0].1.len(), 4);
        for (c, tags) in super::super::entity_data::snapshot_chunk_entities(&ents2, &meta, [cp]) {
            w2.queue_entity_save(c, tags);
        }
        w2.save_all_blocking();
    }

    let mut w3 = World::new(7, &dir_s, false);
    load(&mut w3, cp);
    let mut ents3 = super::super::entity::Entities::default();
    let mut meta3 = AHashMap::new();
    let mut next_eid3 = 900;
    w3.apply_loaded_entities(&mut ents3, &mut next_eid3, &mut meta3, false, 7);
    assert!(ents3.list.is_empty(), "cleared entity chunk should reload empty");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn initial_3x3_load_propagates_cave_skylight_and_persists_complete_flag() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-cave-light-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let stone = rine_data::get().blocks.default_state("minecraft:stone");
    let slab_top = rine_data::get().blocks.parse_state("minecraft:oak_slab[type=top]").unwrap();

    // Seed 3x3 chunks on disk with single-chunk lighting (`light_complete = false`):
    // (0, 0) has a solid cave roof at y=80 (dark cave underneath); (1, 0) is open sky to y=0.
    let store = RegionStore::open(&dir_s);
    for dz in -1..=1 {
        for dx in -1..=1 {
            let mut c = Chunk::new(ChunkPos::new(dx, dz));
            if !(dx == 1 && dz == 0) {
                for x in 0..16 {
                    for z in 0..16 {
                        c.set(x, 80, z, stone);
                    }
                }
            }
            rine_world::light::light_chunk(&mut c);
            assert!(!c.light_complete);
            store.save(&c);
        }
    }
    store.flush();

    let sky_at = |c: &Chunk, x: usize, y: i32, z: usize| -> u8 {
        let sy = ((y - MIN_Y) >> 4) as usize;
        let ly = ((y - MIN_Y) & 15) as usize;
        c.sections[sy].sky.as_ref().map_or(0, |a| {
            let idx = (ly << 8) | (z << 4) | x;
            let b = a[idx >> 1];
            if idx & 1 == 0 { b & 15 } else { b >> 4 }
        })
    };

    let center = ChunkPos::new(0, 0);
    {
        let mut w = World::new(1, &dir_s, false);
        for dz in -1..=1 {
            for dx in -1..=1 {
                load(&mut w, ChunkPos::new(dx, dz));
            }
        }
        // Wait for automatic 3x3 cross-chunk relight queued by `collect_loaded`.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let _ = w.pump_light();
            if w.chunks[&center].chunk.light_complete && w.light_jobs.is_empty() && w.relight.is_empty() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "3x3 initial relight timed out");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let c00 = &w.chunks[&center].chunk;
        assert!(c00.light_complete);
        // Smooth skylight gradient across the chunk border into the cave under y=80.
        assert_eq!(sky_at(c00, 15, 79, 8), 14);
        assert_eq!(sky_at(c00, 14, 79, 8), 13);
        assert_eq!(sky_at(c00, 2, 79, 8), 1);
        assert_eq!(sky_at(c00, 1, 79, 8), 0);

        w.save_all_blocking();
    }

    // Reloading (0, 0) alone in a fresh World restores `light_complete = true` and streams immediately.
    {
        let mut w2 = World::new(1, &dir_s, false);
        load(&mut w2, center);
        assert!(w2.chunks[&center].chunk.light_complete);
        assert!(w2.prepare_chunk_for_stream(center));
        assert_eq!(sky_at(&w2.chunks[&center].chunk, 15, 79, 8), 14);

        // Placing a top slab triggers lighting update (shape occlusion change even though `light_block == 0`).
        w2.set_block(BlockPos::new(8, 90, 8), slab_top);
        assert!(w2.relight.contains(&center) || w2.inc_light_chunks.contains(&center), "top slab must trigger light update via state_light_props");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gen_queue_prioritizes_closest_and_cancels_stale() {
    let q = GenQueue::default();
    let alive = std::sync::atomic::AtomicBool::new(true);
    let mut cancelled = Vec::new();
    let (p_far, p_mid, p_near) = (ChunkPos::new(50, 50), ChunkPos::new(3, 0), ChunkPos::new(0, 1));
    q.push(p_far, true); q.push(p_mid, true); q.push(p_near, true);
    assert_eq!(q.pop_next(&alive, &mut cancelled), Some(p_far));
    assert_eq!(q.pop_next(&alive, &mut cancelled), Some(p_mid));
    assert_eq!(q.pop_next(&alive, &mut cancelled), Some(p_near));
    assert!(cancelled.is_empty());
    q.update_anchors(&[(ChunkPos::new(0, 0), 4)]);
    q.push(ChunkPos::new(20, 20), true);
    q.push(ChunkPos::new(30, 30), false);
    q.push(ChunkPos::new(4, 4), true);
    q.push(ChunkPos::new(1, 0), true);
    q.push(ChunkPos::new(6, 0), true);
    assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(1, 0)));
    assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(4, 4)));
    assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(6, 0)));
    assert_eq!(q.pop_next(&alive, &mut cancelled), Some(ChunkPos::new(30, 30)));
    assert_eq!(q.pop_next(&alive, &mut cancelled), None);
    assert_eq!(cancelled, vec![ChunkPos::new(20, 20)]);
}

#[test]
fn poi_save_all_dispatches_dirty_snapshot_to_io_save_pool() {
    rine_data::init();
    let dir = std::env::temp_dir().join(format!("rine-poi-async-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_s = dir.to_string_lossy().into_owned();
    let pos = (4, 65, 5);
    {
        let mut w = World::new(11, &dir_s, false);
        w.poi.add(pos, rine_world::poi::PoiType::NetherPortal);
        w.save_all();
        // Blocking shutdown waits for any in-flight IO_SAVE_POOL POI batch and flushes.
        w.save_all_blocking();
    }
    let mut reopened = rine_world::PoiManager::open(&dir_s, rine_world::DimensionId::Overworld);
    assert_eq!(reopened.get_type(pos), Some(rine_world::poi::PoiType::NetherPortal));
    let _ = std::fs::remove_dir_all(&dir);
}
