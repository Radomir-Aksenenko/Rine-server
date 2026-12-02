//! `Climate.ParameterList` / `Climate.RTree` (vanilla 26.3). The tree is built with the same sorts and
//! bucketing as `Climate.RTree.build`, so the traversal order (and therefore tie-breaking) is identical.
//! `find` is the pure form of `RTree.search`: the candidate is the leaf of the previous query in the
//! same thread, which the harness clears before every query (see `tools/noise-golden/WorldgenGolden.java`).

use std::cmp::Ordering;

pub const DIMS: usize = 7;
const CHILDREN_PER_NODE: usize = 19;

/// `(Parameter.min, Parameter.max)`, both quantized.
pub type Span = (i64, i64);
pub type Space = [Span; DIMS];
type Space6 = [Span; 6];
type Target6 = [i64; 6];

/// `Climate.quantizeCoord`: `(long)(coord * 10000.0F)`.
#[inline]
pub fn quantize(coord: f32) -> i64 {
    (coord * 10000.0f32) as i64
}

/// `Climate.TargetPoint.toParameterArray()`: six quantized climate values and a zero offset.
pub type Target = [i64; DIMS];

#[derive(Clone, Debug)]
enum Kind {
    Leaf(u16),
    Sub { start: u32, len: u16 },
}

#[derive(Clone, Debug)]
struct Node {
    space: Space,
    kind: Kind,
}

#[derive(Clone, Copy, Debug)]
struct GroupLeaf {
    space6: Space6,
    order: u32,
    biome: u16,
}

#[derive(Clone, Copy, Debug)]
enum GroupKind {
    Leaf { biome: u16, order: u32 },
    Sub { start: u32, len: u16 },
}

#[derive(Clone, Debug)]
struct GroupNode {
    space6: Space6,
    min_order: u32,
    kind: GroupKind,
}

#[derive(Clone, Debug)]
enum DepthGroupIndex {
    Flat(Vec<GroupLeaf>),
    Tree {
        nodes: Vec<GroupNode>,
        children: Vec<u32>,
        root: u32,
    },
}

#[derive(Clone, Debug)]
struct DepthGroup {
    depth_span: Span,
    index: DepthGroupIndex,
}

#[derive(Clone, Debug)]
pub struct ParameterList {
    nodes: Vec<Node>,
    children: Vec<u32>,
    root: u32,
    depth_groups: Vec<DepthGroup>,
}

enum BuildKind {
    Leaf(u16),
    Sub(Vec<u32>),
}

struct BuildNode {
    space: Space,
    kind: BuildKind,
}

struct Builder {
    nodes: Vec<BuildNode>,
}

fn center(span: Span, absolute: bool) -> i64 {
    let c = (span.0 + span.1) / 2;
    if absolute {
        c.abs()
    } else {
        c
    }
}

fn magnitude(space: &Space) -> i64 {
    space.iter().fold(0i64, |acc, s| acc.wrapping_add(center(*s, true)))
}

fn cost(space: &Space) -> i64 {
    space.iter().fold(0i64, |acc, s| acc.wrapping_add((s.1 - s.0).abs()))
}

#[inline]
fn param_distance(span: Span, target: i64) -> i64 {
    (target - span.1).max(span.0 - target).max(0)
}

#[inline]
fn square(v: i64) -> i64 {
    v.wrapping_mul(v)
}

impl Builder {
    fn push(&mut self, space: Space, kind: BuildKind) -> u32 {
        self.nodes.push(BuildNode { space, kind });
        (self.nodes.len() - 1) as u32
    }

    /// `new SubTree(children)`: the parameter space is the span of the children.
    fn sub(&mut self, children: Vec<u32>) -> u32 {
        let mut bounds: [Option<Span>; DIMS] = [None; DIMS];
        for &c in &children {
            let space = self.nodes[c as usize].space;
            for d in 0..DIMS {
                let p = space[d];
                bounds[d] = Some(match bounds[d] {
                    None => p,
                    Some(b) => (p.0.min(b.0), p.1.max(b.1)),
                });
            }
        }
        let mut space = [(0i64, 0i64); DIMS];
        for d in 0..DIMS {
            space[d] = bounds[d].expect("sub tree needs a child");
        }
        self.push(space, BuildKind::Sub(children))
    }

    fn sort_list(&self, list: &mut [u32], dimension: usize, absolute: bool) {
        list.sort_by(|&a, &b| {
            for d in 0..DIMS {
                let dim = (dimension + d) % DIMS;
                let ka = center(self.nodes[a as usize].space[dim], absolute);
                let kb = center(self.nodes[b as usize].space[dim], absolute);
                match ka.cmp(&kb) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            Ordering::Equal
        });
    }

    fn bucketize(&mut self, nodes: &[u32]) -> Vec<u32> {
        let base = CHILDREN_PER_NODE as f64;
        let exponent = ((nodes.len() as f64 - 0.01).ln() / base.ln()).floor();
        let expected = base.powf(exponent) as usize;
        let mut buckets = Vec::new();
        let mut current: Vec<u32> = Vec::new();
        for &n in nodes {
            current.push(n);
            if current.len() >= expected {
                buckets.push(self.sub(std::mem::take(&mut current)));
            }
        }
        if !current.is_empty() {
            buckets.push(self.sub(current));
        }
        buckets
    }

    fn build(&mut self, mut children: Vec<u32>) -> u32 {
        if children.len() == 1 {
            return children[0];
        }
        if children.len() <= CHILDREN_PER_NODE {
            children.sort_by_key(|&c| magnitude(&self.nodes[c as usize].space));
            return self.sub(children);
        }
        let mut min_cost = i64::MAX;
        let mut min_dim = 0usize;
        let mut min_buckets: Vec<u32> = Vec::new();
        for d in 0..DIMS {
            self.sort_list(&mut children, d, false);
            let buckets = self.bucketize(&children);
            let mut total = 0i64;
            for &b in &buckets {
                total = total.wrapping_add(cost(&self.nodes[b as usize].space));
            }
            if min_cost > total {
                min_cost = total;
                min_dim = d;
                min_buckets = buckets;
            }
        }
        self.sort_list(&mut min_buckets, min_dim, true);
        let mut built = Vec::with_capacity(min_buckets.len());
        for &b in &min_buckets {
            let kids = match &self.nodes[b as usize].kind {
                BuildKind::Sub(k) => k.clone(),
                BuildKind::Leaf(_) => unreachable!("buckets are sub trees"),
            };
            built.push(self.build(kids));
        }
        self.sub(built)
    }
}

impl ParameterList {
    /// `Climate.RTree.create(values, 19)`. Leaves are created in list order.
    pub fn new(points: &[(Space, u16)]) -> Self {
        assert!(!points.is_empty(), "need at least one value");
        let mut b = Builder { nodes: Vec::new() };
        let leaves: Vec<u32> = points
            .iter()
            .map(|(space, value)| b.push(*space, BuildKind::Leaf(*value)))
            .collect();
        let build_root = b.build(leaves);
        let mut nodes = Vec::new();
        let mut children = Vec::new();
        fn flatten(src: &[BuildNode], id: u32, nodes: &mut Vec<Node>, children: &mut Vec<u32>) -> u32 {
            let space = src[id as usize].space;
            match &src[id as usize].kind {
                BuildKind::Leaf(v) => {
                    let idx = nodes.len() as u32;
                    nodes.push(Node { space, kind: Kind::Leaf(*v) });
                    idx
                }
                BuildKind::Sub(kids) => {
                    let mut flat_kids = Vec::with_capacity(kids.len());
                    for &k in kids {
                        flat_kids.push(flatten(src, k, nodes, children));
                    }
                    let start = children.len() as u32;
                    let len = flat_kids.len() as u16;
                    children.extend_from_slice(&flat_kids);
                    let idx = nodes.len() as u32;
                    nodes.push(Node { space, kind: Kind::Sub { start, len } });
                    idx
                }
            }
        }
        let root = flatten(&b.nodes, build_root, &mut nodes, &mut children);
        let mut leaves_in_dfs: Vec<(Space, u16, u32)> = Vec::new();
        fn collect_dfs(nodes: &[Node], children: &[u32], id: u32, out: &mut Vec<(Space, u16, u32)>) {
            match nodes[id as usize].kind {
                Kind::Leaf(biome) => {
                    let order = out.len() as u32;
                    out.push((nodes[id as usize].space, biome, order));
                }
                Kind::Sub { start, len } => {
                    for &c in &children[start as usize..start as usize + len as usize] {
                        collect_dfs(nodes, children, c, out);
                    }
                }
            }
        }
        collect_dfs(&nodes, &children, root, &mut leaves_in_dfs);

        let mut grouped: Vec<(Span, Vec<(Space, u16, u32)>)> = Vec::new();
        for (space, biome, order) in leaves_in_dfs {
            let ds = space[4];
            if let Some(pos) = grouped.iter().position(|(s, _)| *s == ds) {
                grouped[pos].1.push((space, biome, order));
            } else {
                grouped.push((ds, vec![(space, biome, order)]));
            }
        }

        let space_to_6d = |s: &Space| -> Space6 { [s[0], s[1], s[2], s[3], s[5], s[6]] };
        let mut depth_groups = Vec::with_capacity(grouped.len());
        for (depth_span, list) in grouped {
            if list.len() <= 16 {
                let flat = list
                    .into_iter()
                    .map(|(sp, biome, order)| GroupLeaf {
                        space6: space_to_6d(&sp),
                        order,
                        biome,
                    })
                    .collect();
                depth_groups.push(DepthGroup {
                    depth_span,
                    index: DepthGroupIndex::Flat(flat),
                });
            } else {
                let mut gb = Builder { nodes: Vec::new() };
                let g_leaves: Vec<u32> = list
                    .iter()
                    .enumerate()
                    .map(|(i, (sp, _, _))| {
                        let mut s7 = *sp;
                        s7[4] = (0, 0);
                        gb.push(s7, BuildKind::Leaf(i as u16))
                    })
                    .collect();
                let g_build_root = gb.build(g_leaves);
                let mut g_nodes = Vec::new();
                let mut g_children = Vec::new();
                fn flatten6(
                    src: &[BuildNode],
                    orig: &[(Space, u16, u32)],
                    id: u32,
                    nodes: &mut Vec<GroupNode>,
                    children: &mut Vec<u32>,
                ) -> (u32, u32) {
                    let s = &src[id as usize].space;
                    let space6: Space6 = [s[0], s[1], s[2], s[3], s[5], s[6]];
                    match &src[id as usize].kind {
                        BuildKind::Leaf(li) => {
                            let (_, biome, order) = orig[*li as usize];
                            let idx = nodes.len() as u32;
                            nodes.push(GroupNode {
                                space6,
                                min_order: order,
                                kind: GroupKind::Leaf { biome, order },
                            });
                            (idx, order)
                        }
                        BuildKind::Sub(kids) => {
                            let mut flat_kids = Vec::with_capacity(kids.len());
                            let mut min_order = u32::MAX;
                            for &k in kids {
                                let (ci, co) = flatten6(src, orig, k, nodes, children);
                                min_order = min_order.min(co);
                                flat_kids.push(ci);
                            }
                            let start = children.len() as u32;
                            let len = flat_kids.len() as u16;
                            children.extend_from_slice(&flat_kids);
                            let idx = nodes.len() as u32;
                            nodes.push(GroupNode {
                                space6,
                                min_order,
                                kind: GroupKind::Sub { start, len },
                            });
                            (idx, min_order)
                        }
                    }
                }
                let (g_root, _) = flatten6(&gb.nodes, &list, g_build_root, &mut g_nodes, &mut g_children);
                depth_groups.push(DepthGroup {
                    depth_span,
                    index: DepthGroupIndex::Tree {
                        nodes: g_nodes,
                        children: g_children,
                        root: g_root,
                    },
                });
            }
        }

        ParameterList {
            nodes,
            children,
            root,
            depth_groups,
        }
    }

    #[inline]
    pub fn depth_group_count(&self) -> usize {
        self.depth_groups.len()
    }

    #[inline]
    fn distance(&self, n: u32, target: &Target) -> i64 {
        let s = &self.nodes[n as usize].space;
        square(param_distance(s[0], target[0]))
            .wrapping_add(square(param_distance(s[1], target[1])))
            .wrapping_add(square(param_distance(s[2], target[2])))
            .wrapping_add(square(param_distance(s[3], target[3])))
            .wrapping_add(square(param_distance(s[4], target[4])))
            .wrapping_add(square(param_distance(s[5], target[5])))
            .wrapping_add(square(param_distance(s[6], target[6])))
    }

    #[inline]
    fn distance6(s: &Space6, t: &Target6) -> i64 {
        square(param_distance(s[0], t[0]))
            .wrapping_add(square(param_distance(s[1], t[1])))
            .wrapping_add(square(param_distance(s[2], t[2])))
            .wrapping_add(square(param_distance(s[3], t[3])))
            .wrapping_add(square(param_distance(s[4], t[4])))
            .wrapping_add(square(param_distance(s[5], t[5])))
    }

    fn search_6d_ordered(
        nodes: &[GroupNode],
        children: &[u32],
        n: u32,
        t6: &Target6,
        best_d6: &mut i64,
        best_order: &mut u32,
        best_biome: &mut u16,
        best_leaf: &mut u32,
    ) {
        if let GroupKind::Sub { start, len } = nodes[n as usize].kind {
            for &child in &children[start as usize..start as usize + len as usize] {
                let cn = &nodes[child as usize];
                let cd = Self::distance6(&cn.space6, t6);
                if cd < *best_d6 || (cd == *best_d6 && cn.min_order < *best_order) {
                    match cn.kind {
                        GroupKind::Leaf { biome, order } => {
                            *best_d6 = cd;
                            *best_order = order;
                            *best_biome = biome;
                            *best_leaf = child;
                        }
                        GroupKind::Sub { .. } => {
                            Self::search_6d_ordered(
                                nodes, children, child, t6, best_d6, best_order, best_biome, best_leaf,
                            );
                        }
                    }
                }
            }
        }
    }

    /// Column biome lookup across a slice of quantized `depths` sharing the other 6 coordinates
    /// in `base_target`, preserving exact vanilla tie-breaking (`find`) bit-for-bit.
    pub fn find_column_depths(
        &self,
        base_target: &Target,
        depths: &[i64],
        out: &mut [u16],
        hints: &mut [Option<u32>],
    ) {
        debug_assert_eq!(depths.len(), out.len());
        let t6: Target6 = [
            base_target[0],
            base_target[1],
            base_target[2],
            base_target[3],
            base_target[5],
            base_target[6],
        ];
        let mut cands_stack = [((0i64, 0i64), 0i64, 0u32, 0u16); 8];
        let mut cands_heap = Vec::new();
        let k = self.depth_groups.len();
        let cands: &mut [(Span, i64, u32, u16)] = if k <= 8 {
            &mut cands_stack[..k]
        } else {
            cands_heap.resize(k, ((0, 0), 0, 0, 0));
            &mut cands_heap
        };

        for (gi, g) in self.depth_groups.iter().enumerate() {
            match &g.index {
                DepthGroupIndex::Flat(leaves) => {
                    let mut best_d6 = i64::MAX;
                    let mut best_order = u32::MAX;
                    let mut best_biome = 0u16;
                    for leaf in leaves {
                        let cd = Self::distance6(&leaf.space6, &t6);
                        if cd < best_d6 || (cd == best_d6 && leaf.order < best_order) {
                            best_d6 = cd;
                            best_order = leaf.order;
                            best_biome = leaf.biome;
                        }
                    }
                    cands[gi] = (g.depth_span, best_d6, best_order, best_biome);
                }
                DepthGroupIndex::Tree { nodes, children, root } => {
                    let mut best_d6 = i64::MAX;
                    let mut best_order = u32::MAX;
                    let mut best_biome = 0u16;
                    let mut best_leaf = 0u32;
                    if let Some(h) = hints.get(gi).copied().flatten() {
                        if let GroupKind::Leaf { biome, order } = nodes[h as usize].kind {
                            best_d6 = Self::distance6(&nodes[h as usize].space6, &t6);
                            best_order = order;
                            best_biome = biome;
                            best_leaf = h;
                        }
                    }
                    let rn = &nodes[*root as usize];
                    let rd = Self::distance6(&rn.space6, &t6);
                    if rd < best_d6 || (rd == best_d6 && rn.min_order < best_order) {
                        match rn.kind {
                            GroupKind::Leaf { biome, order } => {
                                best_d6 = rd;
                                best_order = order;
                                best_biome = biome;
                                best_leaf = *root;
                            }
                            GroupKind::Sub { .. } => {
                                Self::search_6d_ordered(
                                    nodes,
                                    children,
                                    *root,
                                    &t6,
                                    &mut best_d6,
                                    &mut best_order,
                                    &mut best_biome,
                                    &mut best_leaf,
                                );
                            }
                        }
                    }
                    if gi < hints.len() {
                        hints[gi] = Some(best_leaf);
                    }
                    cands[gi] = (g.depth_span, best_d6, best_order, best_biome);
                }
            }
        }

        for (ly, &dv) in depths.iter().enumerate() {
            let mut best_total = i64::MAX;
            let mut best_order = u32::MAX;
            let mut best_biome = 0u16;
            for &(depth_span, d6, order, biome) in cands.iter() {
                let total = d6.wrapping_add(square(param_distance(depth_span, dv)));
                if total < best_total || (total == best_total && order < best_order) {
                    best_total = total;
                    best_order = order;
                    best_biome = biome;
                }
            }
            out[ly] = best_biome;
        }
    }

    /// `RTree.search` bounded by `best_dist` (exclusive). Preserves left-to-right DFS tie-breaking
    /// when seeded with `best = None` and `best_dist = distance(hint) + 1`.
    fn search_bounded(&self, n: u32, target: &Target, best: &mut Option<u32>, best_dist: &mut i64) {
        match self.nodes[n as usize].kind {
            Kind::Leaf(_) => {
                let d = self.distance(n, target);
                if *best_dist > d {
                    *best_dist = d;
                    *best = Some(n);
                }
            }
            Kind::Sub { start, len } => {
                let kids = &self.children[start as usize..start as usize + len as usize];
                for &child in kids {
                    let child_distance = self.distance(child, target);
                    if *best_dist > child_distance {
                        match self.nodes[child as usize].kind {
                            Kind::Leaf(_) => {
                                *best_dist = child_distance;
                                *best = Some(child);
                            }
                            Kind::Sub { .. } => {
                                self.search_bounded(child, target, best, best_dist);
                            }
                        }
                    }
                }
            }
        }
    }

    /// `ParameterList.findValue` with an empty candidate: the biome index of the nearest leaf.
    pub fn find(&self, target: &Target) -> u16 {
        let mut best = None;
        let mut best_dist = i64::MAX;
        self.search_bounded(self.root, target, &mut best, &mut best_dist);
        let leaf = best.expect("search always finds a leaf");
        match self.nodes[leaf as usize].kind {
            Kind::Leaf(v) => v,
            Kind::Sub { .. } => unreachable!("search returns leaves"),
        }
    }

    /// Exact vanilla `Climate.RTree.search` with `lastResult` candidate reuse: when another
    /// leaf ties the candidate's distance, the previous leaf wins (strict `>` comparison).
    #[inline]
    pub fn find_vanilla_cached(&self, target: &Target, last_leaf: &mut Option<u32>) -> u16 {
        let mut best = *last_leaf;
        let mut best_dist = match best {
            Some(h) => self.distance(h, target),
            None => i64::MAX,
        };
        self.search_bounded(self.root, target, &mut best, &mut best_dist);
        let leaf = best.expect("search always finds a leaf");
        *last_leaf = Some(leaf);
        match self.nodes[leaf as usize].kind {
            Kind::Leaf(v) => v,
            Kind::Sub { .. } => unreachable!("search returns leaves"),
        }
    }

    /// Column-coherent lookup seeded with the previous leaf in the same column, matching `find` bit-for-bit.
    #[inline]
    pub fn find_with_hint(&self, target: &Target, last_leaf: &mut Option<u32>) -> u16 {
        let mut best = None;
        let mut best_dist = match *last_leaf {
            Some(h) => self.distance(h, target).saturating_add(1),
            None => i64::MAX,
        };
        self.search_bounded(self.root, target, &mut best, &mut best_dist);
        let leaf = match best {
            Some(l) => l,
            None => {
                let mut fb_dist = i64::MAX;
                self.search_bounded(self.root, target, &mut best, &mut fb_dist);
                best.expect("search always finds a leaf")
            }
        };
        *last_leaf = Some(leaf);
        match self.nodes[leaf as usize].kind {
            Kind::Leaf(v) => v,
            Kind::Sub { .. } => unreachable!("search returns leaves"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::quantize;
    use crate::overworld::biome::Biomes;

    #[test]
    fn column_depth_lookup_matches_vanilla_find() {
        let biomes = Biomes::overworld(1592598566);
        let list = &biomes.list;
        let mut hints = vec![None; list.depth_group_count()];
        let mut depths = Vec::with_capacity(96);
        for ly in 0..96 {
            depths.push(quantize(-0.5 + (ly as f32) * 0.02));
        }
        let mut out = vec![0u16; depths.len()];
        for col in 0..64 {
            let t = [
                quantize(((col * 17) % 21) as f32 * 0.1 - 1.0),
                quantize(((col * 31) % 21) as f32 * 0.1 - 1.0),
                quantize(((col * 13) % 21) as f32 * 0.1 - 1.0),
                quantize(((col * 7) % 21) as f32 * 0.1 - 1.0),
                0,
                quantize(((col * 23) % 21) as f32 * 0.1 - 1.0),
                0,
            ];
            list.find_column_depths(&t, &depths, &mut out, &mut hints);
            for (ly, &dv) in depths.iter().enumerate() {
                let mut full = t;
                full[4] = dv;
                assert_eq!(out[ly], list.find(&full), "col={col} ly={ly} depth={dv}");
            }
        }
    }
}
