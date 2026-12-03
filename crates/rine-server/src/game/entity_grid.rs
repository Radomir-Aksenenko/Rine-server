//! Reusable O(P + C) macro-grid helper for collecting chunks near active players.

use ahash::{AHashMap, AHashSet};
use rine_world::ChunkPos;

/// Reusable scratch for O(P + C) chunk-near-players collection across ticks and spawner.
#[derive(Default)]
pub(crate) struct MacroGridScratch {
    pub(crate) player_chunks: AHashSet<ChunkPos>,
    pub(crate) pc_vec: Vec<ChunkPos>,
    seen: AHashSet<ChunkPos>,
    map: AHashMap<(i32, i32), u32>,
    counts: Vec<u32>,
    starts: Vec<u32>,
    cursors: Vec<u32>,
    items: Vec<ChunkPos>,
}

/// Collects loaded chunks within Chebyshev `radius` of any player chunk in `sc.pc_vec` in O(P + C).
pub(crate) fn collect_chunks_near_players(
    world: &crate::game::world::World,
    radius: i32,
    sc: &mut MacroGridScratch,
    mut emit: impl FnMut(ChunkPos),
) {
    let pc_vec = &sc.pc_vec;
    if pc_vec.is_empty() {
        return;
    }
    let side = (2 * radius + 1).max(1) as usize;
    let area = pc_vec.len().saturating_mul(side.saturating_mul(side));
    if pc_vec.len() <= 16 && world.chunks.len() <= area {
        for &cp in world.chunks.keys() {
            if pc_vec.iter().any(|p| (p.x - cp.x).abs() <= radius && (p.z - cp.z).abs() <= radius) { emit(cp); }
        }
        return;
    }
    if area < world.chunks.len() {
        let single = pc_vec.len() == 1;
        if !single {
            sc.seen.clear();
            let need = area.saturating_sub(sc.seen.capacity());
            if need > 0 { sc.seen.reserve(need); }
        }
        for &pc in pc_vec {
            for dx in -radius..=radius { for dz in -radius..=radius {
                let q = ChunkPos::new(pc.x + dx, pc.z + dz);
                if world.chunks.contains_key(&q) && (single || sc.seen.insert(q)) { emit(q); }
            }}
        }
        return;
    }
    let shift = ((radius as u32).max(1) + 1).next_power_of_two().trailing_zeros();
    sc.map.clear(); sc.counts.clear();
    for &pc in pc_vec {
        let k = (pc.x >> shift, pc.z >> shift);
        let cid = *sc.map.entry(k).or_insert_with(|| { let id = sc.counts.len() as u32; sc.counts.push(0); id });
        sc.counts[cid as usize] += 1;
    }
    sc.starts.clear(); sc.starts.reserve(sc.counts.len() + 1);
    let mut sum = 0u32;
    sc.starts.push(0);
    for &c in &sc.counts { sum += c; sc.starts.push(sum); }
    sc.cursors.clear(); sc.cursors.extend_from_slice(&sc.starts[..sc.counts.len()]);
    sc.items.resize(sum as usize, ChunkPos::new(0, 0));
    for &pc in pc_vec {
        let cid = sc.map[&(pc.x >> shift, pc.z >> shift)] as usize;
        let dst = &mut sc.cursors[cid];
        sc.items[*dst as usize] = pc;
        *dst += 1;
    }
    for &cp in world.chunks.keys() {
        let (bx, bz) = (cp.x >> shift, cp.z >> shift);
        'hit: for dx in -1..=1 { for dz in -1..=1 {
            let Some(&cid) = sc.map.get(&(bx + dx, bz + dz)) else { continue };
            for p in &sc.items[sc.starts[cid as usize] as usize..sc.starts[cid as usize + 1] as usize] {
                if (p.x - cp.x).abs() <= radius && (p.z - cp.z).abs() <= radius { emit(cp); break 'hit; }
            }
        }}
    }
}
