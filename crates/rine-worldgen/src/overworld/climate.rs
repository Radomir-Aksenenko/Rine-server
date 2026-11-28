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

#[derive(Clone, Debug)]
pub struct ParameterList {
    nodes: Vec<Node>,
    children: Vec<u32>,
    root: u32,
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
        ParameterList { nodes, children, root }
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
