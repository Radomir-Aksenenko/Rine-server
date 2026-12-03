//! Random block ticks (vanilla `ServerChunkCache.tickChunks` ->
//! `ServerLevel.tickChunk`).
//!
//! Vanilla, per game tick, for every entity-ticking chunk (Chebyshev distance
//! <= simulation distance from a player that has chunk tickets), in that
//! chunk:
//! - `randomTickSpeed` times: with chance 1/48, precipitation at a random
//!   column (`tickPrecipitation`: freezing water, snow layers, cauldrons);
//! - for every section with randomly ticking blocks, `randomTickSpeed` times:
//!   a uniformly random position in the section; if its state is randomly
//!   ticking, `randomTick`; then if its fluid is randomly ticking (lava),
//!   the fluid's `randomTick` too (lava blocks get both: MC-224294).
//!
//! The level's random source is seeded from the clock in vanilla, so the
//! exact rolls are not observable. Rine keeps the distribution and the
//! per-tick structure: the same number of attempts per section, uniform
//! positions, the same per-block chances.
//!
//! Speed: the set of ticking chunks is kept incrementally (a player moving
//! to another chunk adjusts reference counts; nothing is rebuilt per tick).
//! Sections without ticking blocks are skipped by their counter. Sampling
//! is read-only and runs in parallel on groups of chunks with a per-chunk
//! random stream; the hits are applied serially in chunk order, so the
//! result does not depend on the thread count.

use super::Rng;
use crate::game::Game;
use ahash::AHashMap;
use rayon::prelude::*;
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use std::sync::OnceLock;

/// One sampled position whose block (and maybe fluid) ticks.
#[derive(Clone, Copy, Debug)]
pub enum Hit {
    Block(BlockPos, u16),
    /// A column chosen for `tickPrecipitation` (block x, z).
    Precip(i32, i32),
}

#[inline]
fn dim_idx(dim: DimensionId) -> usize {
    match dim {
        DimensionId::Overworld => 0,
        DimensionId::Nether => 1,
        DimensionId::End => 2,
    }
}

#[derive(Default)]
pub struct State {
    /// Dimension and chunk of each player that holds simulation tickets, by player slot.
    centers: Vec<Option<(DimensionId, ChunkPos)>>,
    /// Number of players whose simulation square covers each chunk, per dimension.
    refs: [AHashMap<ChunkPos, u16>; 3],
    /// Chunks with refs, sorted per dimension; rebuilt only when refs change.
    list: [Vec<ChunkPos>; 3],
    hits_buf: Vec<Hit>,
    group_bufs: Vec<Vec<Hit>>,
    dirty: [bool; 3],
    radius: i32,
}

static SPEED: OnceLock<Option<usize>> = OnceLock::new();
static SPECTATORS: OnceLock<Option<usize>> = OnceLock::new();

fn rule_idx(cell: &OnceLock<Option<usize>>, name: &str) -> Option<usize> {
    *cell.get_or_init(|| crate::game::cmd::rules::GameRules::index(name))
}

fn int_rule(g: &Game, cell: &OnceLock<Option<usize>>, name: &str, default: i32) -> i32 {
    match rule_idx(cell, name).map(|i| g.rules.get(i)) {
        Some(crate::game::cmd::rules::Value::Int(v)) => v,
        Some(crate::game::cmd::rules::Value::Bool(b)) => b as i32,
        None => default,
    }
}

fn add_square(st: &mut State, dim: DimensionId, c: ChunkPos, delta: i32) {
    let di = dim_idx(dim);
    let r = st.radius;
    let refs = &mut st.refs[di];
    for dx in -r..=r {
        for dz in -r..=r {
            let k = ChunkPos::new(c.x + dx, c.z + dz);
            if delta > 0 {
                *refs.entry(k).or_insert(0) += 1;
            } else if let Some(v) = refs.get_mut(&k) {
                *v -= 1;
                if *v == 0 {
                    refs.remove(&k);
                }
            }
        }
    }
    st.dirty[di] = true;
}

/// Bring the ticking-chunk set up to date with player positions across all dimensions.
fn update_centers(g: &mut Game) {
    let radius = g.shared.config.simulation_distance as i32;
    let spectators = int_rule(g, &SPECTATORS, "spectators_generate_chunks", 1) != 0;
    let mut st = std::mem::take(&mut g.blocks.random);
    if st.radius != radius {
        st.centers.fill(None);
        for r in &mut st.refs {
            r.clear();
        }
        st.radius = radius;
        st.dirty = [true; 3];
    }
    if st.centers.len() < g.players.len() {
        st.centers.resize(g.players.len(), None);
    }
    // players that left or stopped holding tickets
    for s in 0..st.centers.len() {
        let Some((old_dim, old_c)) = st.centers[s] else { continue };
        let keep = g
            .players
            .get(s)
            .and_then(|p| p.as_ref())
            .is_some_and(|p| !(p.gamemode == 3 && !spectators));
        if !keep {
            st.centers[s] = None;
            add_square(&mut st, old_dim, old_c, -1);
        }
    }
    for p in g.players.iter().flatten() {
        // `ChunkMap.skipPlayer`: spectators hold no tickets unless the rule allows
        if p.gamemode == 3 && !spectators {
            continue;
        }
        let cur = (p.dim, ChunkPos::of_block(p.pos[0].floor() as i32, p.pos[2].floor() as i32));
        match st.centers[p.slot] {
            Some(old) if old == cur => {}
            Some((old_dim, old_c)) => {
                add_square(&mut st, old_dim, old_c, -1);
                add_square(&mut st, cur.0, cur.1, 1);
                st.centers[p.slot] = Some(cur);
            }
            None => {
                add_square(&mut st, cur.0, cur.1, 1);
                st.centers[p.slot] = Some(cur);
            }
        }
    }
    for di in 0..3 {
        if st.dirty[di] {
            st.list[di].clear();
            st.list[di].extend(st.refs[di].keys().copied());
            st.list[di].sort_unstable_by_key(|c| (c.x, c.z));
            st.dirty[di] = false;
        }
    }
    g.blocks.random = st;
}

/// Sample one chunk: the precipitation columns and randomly ticking blocks.
#[cfg(test)]
fn sample_chunk(c: &rine_world::Chunk, speed: i32, rng: &mut Rng, out: &mut Vec<Hit>) {
    sample_chunk_with(c, speed, rng, &rine_data::get().blocks, out);
}

fn sample_chunk_with(c: &rine_world::Chunk, speed: i32, rng: &mut Rng, b: &rine_data::blocks::Blocks, out: &mut Vec<Hit>) {
    let (bx, bz) = (c.pos.x * 16, c.pos.z * 16);
    // `tickChunk`: ice and snow (Overworld only; Nether has ceiling and End has no weather)
    if c.dim == DimensionId::Overworld {
        for _ in 0..speed {
            if rng.next_int(48) == 0 {
                let r = rng.next_u32();
                out.push(Hit::Precip(bx + (r & 15) as i32, bz + ((r >> 8) & 15) as i32));
            }
        }
    }
    let min_y = c.min_y();
    for (si, sec) in c.sections.iter().enumerate() {
        if sec.ticking == 0 {
            continue;
        }
        let y0 = min_y + si as i32 * 16;
        if sec.blocks.is_none() {
            let st = sec.single;
            let ticks = b.has(st, flag::RANDOM_TICK);
            for _ in 0..speed {
                let i = (rng.next_u32() & 4095) as usize;
                if ticks {
                    out.push(Hit::Block(BlockPos::new(bx + (i & 15) as i32, y0 + (i >> 8) as i32, bz + ((i >> 4) & 15) as i32), st));
                }
            }
            continue;
        }
        for _ in 0..speed {
            let i = (rng.next_u32() & 4095) as usize;
            let st = sec.get(i);
            if b.has(st, flag::RANDOM_TICK) {
                out.push(Hit::Block(BlockPos::new(bx + (i & 15) as i32, y0 + (i >> 8) as i32, bz + ((i >> 4) & 15) as i32), st));
            }
        }
    }
}

/// Chunks per parallel work item.
const GROUP: usize = 32;

/// Random ticks for this game tick across all dimensions. Call between fluid ticks and block
/// events (vanilla `ServerLevel.tick` order). Stops under `/tick freeze`.
pub fn tick(g: &mut Game) {
    update_centers(g);
    let speed = int_rule(g, &SPEED, "random_tick_speed", 3);
    if speed <= 0 {
        return;
    }
    let base_seed = g.blocks.seed ^ g.tick.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    let b = &rine_data::get().blocks;
    for dim in DimensionId::ALL {
        let di = dim_idx(dim);
        let list = std::mem::take(&mut g.blocks.random.list[di]);
        if list.is_empty() {
            g.blocks.random.list[di] = list;
            continue;
        }
        let seed = base_seed ^ (di as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        if list.len() <= GROUP {
            let mut hits = std::mem::take(&mut g.blocks.random.hits_buf);
            hits.clear();
            let w = g.dim_world(dim);
            for cp in &list {
                if !w.is_chunk_block_ticking_cached(*cp) {
                    continue;
                }
                if let Some(slot) = w.chunks.get(cp) {
                    let mut rng = Rng::derive(seed, cp.x as i64, cp.z as i64);
                    sample_chunk_with(&slot.chunk, speed, &mut rng, b, &mut hits);
                }
            }
            g.blocks.random.list[di] = list;
            if !hits.is_empty() {
                let mut rng = Rng::derive(seed, i64::MIN, di as i64);
                crate::game::redstone::random_ticks_dim(g, dim, &hits, &mut rng);
            }
            g.blocks.random.hits_buf = hits;
        } else {
            let n_groups = (list.len() + GROUP - 1) / GROUP;
            let mut group_bufs = std::mem::take(&mut g.blocks.random.group_bufs);
            if group_bufs.len() < n_groups {
                group_bufs.resize_with(n_groups, Vec::new);
            }
            {
                let w = g.dim_world(dim);
                group_bufs[..n_groups].par_iter_mut().zip(list.par_chunks(GROUP)).for_each(|(out, grp)| {
                    out.clear();
                    for cp in grp {
                        if !w.is_chunk_block_ticking_cached(*cp) {
                            continue;
                        }
                        if let Some(slot) = w.chunks.get(cp) {
                            let mut rng = Rng::derive(seed, cp.x as i64, cp.z as i64);
                            sample_chunk_with(&slot.chunk, speed, &mut rng, b, out);
                        }
                    }
                });
            }
            g.blocks.random.list[di] = list;
            let mut rng = Rng::derive(seed, i64::MIN, di as i64);
            for hits in &group_bufs[..n_groups] {
                if !hits.is_empty() {
                    crate::game::redstone::random_ticks_dim(g, dim, hits, &mut rng);
                }
            }
            g.blocks.random.group_bufs = group_bufs;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_world::MIN_Y;

    #[test]
    fn sampling_hits_only_ticking_states_with_vanilla_rate() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let mut c = rine_world::Chunk::new(ChunkPos::new(0, 0));
        let wheat = b.default_state("wheat");
        // one section full of wheat, one with a single wheat
        c.sections[5].fill(wheat);
        c.sections[6].set(0, wheat);
        let mut rng = Rng::new(1);
        let mut out = Vec::new();
        let rounds = 2000;
        for _ in 0..rounds {
            sample_chunk(&c, 3, &mut rng, &mut out);
        }
        let full = out.iter().filter(|h| matches!(h, Hit::Block(p, _) if p.y >= MIN_Y + 80 && p.y < MIN_Y + 96)).count();
        let single = out.iter().filter(|h| matches!(h, Hit::Block(p, _) if p.y >= MIN_Y + 96 && p.y < MIN_Y + 112)).count();
        let precip = out.iter().filter(|h| matches!(h, Hit::Precip(..))).count();
        // full section: every attempt hits
        assert_eq!(full, rounds * 3);
        // one block in 4096: expected 1.46 hits over 6000 attempts
        assert!(single <= 10, "{single}");
        // 1/48 per attempt: expected 125
        assert!((80..180).contains(&precip), "{precip}");
        for h in &out {
            if let Hit::Block(p, st) = h {
                assert_eq!(*st, wheat);
                assert!((0..16).contains(&p.x) && (0..16).contains(&p.z));
            }
        }
    }

    #[test]
    fn squares_add_and_remove() {
        let mut st = State { radius: 2, ..Default::default() };
        let ow = DimensionId::Overworld;
        add_square(&mut st, ow, ChunkPos::new(0, 0), 1);
        add_square(&mut st, ow, ChunkPos::new(1, 0), 1);
        assert_eq!(st.refs[0].len(), 30);
        assert_eq!(st.refs[0][&ChunkPos::new(0, 0)], 2);
        add_square(&mut st, ow, ChunkPos::new(0, 0), -1);
        assert_eq!(st.refs[0].len(), 25);
        add_square(&mut st, ow, ChunkPos::new(1, 0), -1);
        assert!(st.refs[0].is_empty());
    }

    #[test]
    fn sampling_nether_and_end_uses_dim_min_y_and_skips_precip() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let wart = b.default_state("nether_wart");
        let mut c = rine_world::Chunk::new_for(ChunkPos::new(0, 0), DimensionId::Nether);
        c.sections[2].fill(wart); // y = 0 + 32..48
        let mut rng = Rng::new(42);
        let mut out = Vec::new();
        for _ in 0..200 {
            sample_chunk(&c, 3, &mut rng, &mut out);
        }
        assert!(out.iter().all(|h| matches!(h, Hit::Block(p, st) if *st == wart && (32..48).contains(&p.y))));
        assert_eq!(out.len(), 600);

        let chorus = b.default_state("chorus_flower");
        let mut ec = rine_world::Chunk::new_for(ChunkPos::new(0, 0), DimensionId::End);
        ec.sections[4].fill(chorus); // y = 0 + 64..80
        out.clear();
        for _ in 0..50 {
            sample_chunk(&ec, 3, &mut rng, &mut out);
        }
        assert!(out.iter().all(|h| matches!(h, Hit::Block(p, st) if *st == chorus && (64..80).contains(&p.y))));
        assert_eq!(out.len(), 150);
    }

    #[ignore]
    #[test]
    fn bench_random_tick_441_chunks() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let wheat = b.default_state("wheat");
        let stone = b.default_state("stone");
        let mut chunks = Vec::with_capacity(441);
        for cx in -10..=10 {
            for cz in -10..=10 {
                let mut c = rine_world::Chunk::new(ChunkPos::new(cx, cz));
                c.sections[4].fill(stone);
                c.sections[5].set(0, wheat);
                c.sections[6].fill(wheat);
                chunks.push(c);
            }
        }
        let mut group_bufs: Vec<Vec<Hit>> = Vec::new();
        let t0 = std::time::Instant::now();
        let mut total_hits = 0usize;
        for tick in 0..200u64 {
            let seed = tick.wrapping_mul(0xD6E8_FEB8_6659_FD93);
            let n_groups = (chunks.len() + GROUP - 1) / GROUP;
            if group_bufs.len() < n_groups {
                group_bufs.resize_with(n_groups, Vec::new);
            }
            group_bufs[..n_groups].par_iter_mut().zip(chunks.par_chunks(GROUP)).for_each(|(out, grp)| {
                out.clear();
                for c in grp {
                    let mut rng = Rng::derive(seed, c.pos.x as i64, c.pos.z as i64);
                    sample_chunk_with(c, 3, &mut rng, b, out);
                }
            });
            for h in &group_bufs[..n_groups] {
                total_hits += h.len();
            }
        }
        let dt = t0.elapsed();
        println!("random_tick 441 chunks x 200 ticks: {dt:?} ({total_hits} hits)");
    }
}
