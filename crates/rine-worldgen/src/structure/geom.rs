//! Vanilla 26.3 structure geometry: `BoundingBox`, `Rotation`, `Mirror`, `Dir`,
//! `FrontAndTop`, coordinate transforms (`StructureTemplate.transform`), and
//! `BitSetVoxelShape` (for Jigsaw collision & edge shape updates).

use crate::random::Rng;

pub type Pos = (i32, i32, i32);

/// Vanilla `net.minecraft.core.Direction` (3D indices: Down=0, Up=1, North=2, South=3, West=4, East=5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Dir {
    Down = 0,
    Up = 1,
    North = 2,
    South = 3,
    West = 4,
    East = 5,
}

impl Dir {
    pub const ALL: [Dir; 6] = [Dir::Down, Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East];
    /// `Direction.Plane.HORIZONTAL` order: North, East, South, West.
    pub const HORIZONTAL: [Dir; 4] = [Dir::North, Dir::East, Dir::South, Dir::West];
    /// 2D data index order (`Direction.from2DDataValue`): South=0, West=1, North=2, East=3.
    pub const BY_2D: [Dir; 4] = [Dir::South, Dir::West, Dir::North, Dir::East];

    #[inline]
    pub const fn from_3d(i: usize) -> Dir {
        match i % 6 {
            0 => Dir::Down,
            1 => Dir::Up,
            2 => Dir::North,
            3 => Dir::South,
            4 => Dir::West,
            _ => Dir::East,
        }
    }

    #[inline]
    pub const fn from_2d(i: i32) -> Dir {
        Self::BY_2D[(i.rem_euclid(4)) as usize]
    }

    #[inline]
    pub const fn to_2d(self) -> i32 {
        match self {
            Dir::South => 0,
            Dir::West => 1,
            Dir::North => 2,
            Dir::East => 3,
            _ => -1,
        }
    }

    #[inline]
    pub const fn step(self) -> Pos {
        match self {
            Dir::Down => (0, -1, 0),
            Dir::Up => (0, 1, 0),
            Dir::North => (0, 0, -1),
            Dir::South => (0, 0, 1),
            Dir::West => (-1, 0, 0),
            Dir::East => (1, 0, 0),
        }
    }

    #[inline]
    pub const fn dx(self) -> i32 {
        self.step().0
    }

    #[inline]
    pub const fn dy(self) -> i32 {
        self.step().1
    }

    #[inline]
    pub const fn dz(self) -> i32 {
        self.step().2
    }

    #[inline]
    pub const fn offset(self, (x, y, z): Pos, n: i32) -> Pos {
        let (dx, dy, dz) = self.step();
        (x + dx * n, y + dy * n, z + dz * n)
    }

    #[inline]
    pub const fn opposite(self) -> Dir {
        match self {
            Dir::Down => Dir::Up,
            Dir::Up => Dir::Down,
            Dir::North => Dir::South,
            Dir::South => Dir::North,
            Dir::West => Dir::East,
            Dir::East => Dir::West,
        }
    }

    #[inline]
    pub const fn clock_wise(self) -> Dir {
        match self {
            Dir::North => Dir::East,
            Dir::East => Dir::South,
            Dir::South => Dir::West,
            Dir::West => Dir::North,
            other => other,
        }
    }

    #[inline]
    pub const fn counter_clock_wise(self) -> Dir {
        match self {
            Dir::North => Dir::West,
            Dir::West => Dir::South,
            Dir::South => Dir::East,
            Dir::East => Dir::North,
            other => other,
        }
    }

    #[inline]
    pub const fn is_horizontal(self) -> bool {
        !matches!(self, Dir::Down | Dir::Up)
    }

    #[inline]
    pub const fn axis(self) -> Axis {
        match self {
            Dir::West | Dir::East => Axis::X,
            Dir::Down | Dir::Up => Axis::Y,
            Dir::North | Dir::South => Axis::Z,
        }
    }

    #[inline]
    pub const fn as_name(self) -> &'static str {
        match self {
            Dir::Down => "down",
            Dir::Up => "up",
            Dir::North => "north",
            Dir::South => "south",
            Dir::West => "west",
            Dir::East => "east",
        }
    }

    pub fn from_name(s: &str) -> Option<Dir> {
        Some(match s {
            "down" => Dir::Down,
            "up" => Dir::Up,
            "north" => Dir::North,
            "south" => Dir::South,
            "west" => Dir::West,
            "east" => Dir::East,
            _ => return None,
        })
    }

    #[inline]
    pub fn random_horizontal(rng: &mut impl Rng) -> Dir {
        Self::HORIZONTAL[rng.next_int_bound(4) as usize]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn from_name(s: &str) -> Option<Axis> {
        Some(match s {
            "x" | "X" => Axis::X,
            "y" | "Y" => Axis::Y,
            "z" | "Z" => Axis::Z,
            _ => return None,
        })
    }
}

/// Vanilla `net.minecraft.world.level.block.Rotation`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Rotation {
    #[default]
    None = 0,
    Cw90 = 1,
    Cw180 = 2,
    Ccw90 = 3,
}

impl Rotation {
    pub const ALL: [Rotation; 4] = [Rotation::None, Rotation::Cw90, Rotation::Cw180, Rotation::Ccw90];

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Rotation {
        match v & 3 {
            0 => Rotation::None,
            1 => Rotation::Cw90,
            2 => Rotation::Cw180,
            _ => Rotation::Ccw90,
        }
    }

    pub fn from_name(s: &str) -> Option<Rotation> {
        Some(match s {
            "none" | "NONE" => Rotation::None,
            "clockwise_90" | "CLOCKWISE_90" => Rotation::Cw90,
            "180" | "clockwise_180" | "CLOCKWISE_180" => Rotation::Cw180,
            "counterclockwise_90" | "COUNTERCLOCKWISE_90" => Rotation::Ccw90,
            _ => return None,
        })
    }

    pub const fn as_name(self) -> &'static str {
        match self {
            Rotation::None => "NONE",
            Rotation::Cw90 => "CLOCKWISE_90",
            Rotation::Cw180 => "CLOCKWISE_180",
            Rotation::Ccw90 => "COUNTERCLOCKWISE_90",
        }
    }

    #[inline]
    pub fn random(rng: &mut impl Rng) -> Rotation {
        Self::ALL[rng.next_int_bound(4) as usize]
    }

    /// `Rotation.getShuffled(RandomSource)` using vanilla `Util.toShuffledList`.
    pub fn shuffled(rng: &mut impl Rng) -> [Rotation; 4] {
        let mut a = Self::ALL;
        // Vanilla `Util.shuffle`: for i in len down to 2: swap(i-1, rng.nextInt(i))
        for i in (2..=4).rev() {
            let j = rng.next_int_bound(i as i32) as usize;
            a.swap(i - 1, j);
        }
        a
    }

    #[inline]
    pub const fn rotated(self, other: Rotation) -> Rotation {
        Self::from_u8((self as u8 + other as u8) & 3)
    }

    #[inline]
    pub const fn rotate_dir(self, d: Dir) -> Dir {
        if !d.is_horizontal() {
            return d;
        }
        match self {
            Rotation::None => d,
            Rotation::Cw90 => d.clock_wise(),
            Rotation::Cw180 => d.opposite(),
            Rotation::Ccw90 => d.counter_clock_wise(),
        }
    }

    /// `Entity.rotate(Rotation)` yaw delta in degrees.
    #[inline]
    pub fn rotate_yaw(self, yaw: f32) -> f32 {
        let wrapped = ((yaw + 180.0).rem_euclid(360.0)) - 180.0;
        match self {
            Rotation::None => wrapped,
            Rotation::Cw90 => wrapped + 90.0,
            Rotation::Cw180 => wrapped + 180.0,
            Rotation::Ccw90 => wrapped + 270.0,
        }
    }
}

/// Vanilla `net.minecraft.world.level.block.Mirror`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Mirror {
    #[default]
    None = 0,
    LeftRight = 1,
    FrontBack = 2,
}

impl Mirror {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn from_u8(v: u8) -> Mirror {
        match v {
            1 => Mirror::LeftRight,
            2 => Mirror::FrontBack,
            _ => Mirror::None,
        }
    }

    pub fn from_name(s: &str) -> Option<Mirror> {
        Some(match s {
            "none" | "NONE" => Mirror::None,
            "left_right" | "LEFT_RIGHT" => Mirror::LeftRight,
            "front_back" | "FRONT_BACK" => Mirror::FrontBack,
            _ => return None,
        })
    }

    pub const fn as_name(self) -> &'static str {
        match self {
            Mirror::None => "NONE",
            Mirror::LeftRight => "LEFT_RIGHT",
            Mirror::FrontBack => "FRONT_BACK",
        }
    }

    #[inline]
    pub const fn mirror_dir(self, d: Dir) -> Dir {
        match self {
            Mirror::LeftRight => match d {
                Dir::North => Dir::South,
                Dir::South => Dir::North,
                other => other,
            },
            Mirror::FrontBack => match d {
                Dir::West => Dir::East,
                Dir::East => Dir::West,
                other => other,
            },
            Mirror::None => d,
        }
    }

    /// `Entity.mirror(Mirror)` yaw transform in degrees.
    #[inline]
    pub fn mirror_yaw(self, yaw: f32) -> f32 {
        let w = ((yaw + 180.0).rem_euclid(360.0)) - 180.0;
        match self {
            Mirror::LeftRight => -w + 180.0,
            Mirror::FrontBack => -w,
            Mirror::None => w,
        }
    }
}

/// Vanilla `FrontAndTop` orientation of `minecraft:jigsaw`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrontAndTop {
    pub front: Dir,
    pub top: Dir,
}

impl FrontAndTop {
    pub fn parse(s: &str) -> Option<Self> {
        let (f, t) = s.split_once('_')?;
        Some(Self { front: Dir::from_name(f)?, top: Dir::from_name(t)? })
    }

    pub fn of_jigsaw_state(state: u16) -> Option<Self> {
        let blocks = &rine_data::get().blocks;
        let prop = blocks.get_prop(state, "orientation")?;
        Self::parse(prop)
    }
}

/// Vanilla `net.minecraft.world.level.levelgen.structure.BoundingBox` (inclusive min..=max).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BoundingBox {
    pub min_x: i32,
    pub min_y: i32,
    pub min_z: i32,
    pub max_x: i32,
    pub max_y: i32,
    pub max_z: i32,
}

impl BoundingBox {
    #[inline]
    pub const fn new(min_x: i32, min_y: i32, min_z: i32, max_x: i32, max_y: i32, max_z: i32) -> Self {
        Self {
            min_x: if min_x < max_x { min_x } else { max_x },
            min_y: if min_y < max_y { min_y } else { max_y },
            min_z: if min_z < max_z { min_z } else { max_z },
            max_x: if min_x > max_x { min_x } else { max_x },
            max_y: if min_y > max_y { min_y } else { max_y },
            max_z: if min_z > max_z { min_z } else { max_z },
        }
    }

    #[inline]
    pub const fn from_pos((x, y, z): Pos) -> Self {
        Self { min_x: x, min_y: y, min_z: z, max_x: x, max_y: y, max_z: z }
    }

    #[inline]
    pub const fn from_corners(a: Pos, b: Pos) -> Self {
        Self::new(a.0, a.1, a.2, b.0, b.1, b.2)
    }

    #[inline]
    pub const fn chunk_box(cx: i32, cz: i32, min_y: i32, max_y: i32) -> Self {
        Self {
            min_x: cx * 16,
            min_y,
            min_z: cz * 16,
            max_x: cx * 16 + 15,
            max_y,
            max_z: cz * 16 + 15,
        }
    }

    #[inline]
    pub const fn infinite() -> Self {
        Self {
            min_x: i32::MIN,
            min_y: i32::MIN,
            min_z: i32::MIN,
            max_x: i32::MAX,
            max_y: i32::MAX,
            max_z: i32::MAX,
        }
    }

    /// Exact vanilla `StructurePiece.makeBoundingBox(x, y, z, dir, width, height, depth)`.
    #[inline]
    pub const fn make_oriented(x: i32, y: i32, z: i32, dir: Dir, w: i32, h: i32, d: i32) -> Self {
        if matches!(dir, Dir::West | Dir::East) {
            Self::new(x, y, z, x + d - 1, y + h - 1, z + w - 1)
        } else {
            Self::new(x, y, z, x + w - 1, y + h - 1, z + d - 1)
        }
    }

    /// Exact vanilla `BoundingBox.orientBox`.
    pub const fn orient_box(
        foot_x: i32,
        foot_y: i32,
        foot_z: i32,
        off_x: i32,
        off_y: i32,
        off_z: i32,
        width: i32,
        height: i32,
        depth: i32,
        dir: Dir,
    ) -> Self {
        match dir {
            Dir::North => Self {
                min_x: foot_x + off_x,
                min_y: foot_y + off_y,
                min_z: foot_z - depth + 1 + off_z,
                max_x: foot_x + width - 1 + off_x,
                max_y: foot_y + height - 1 + off_y,
                max_z: foot_z + off_z,
            },
            Dir::South => Self {
                min_x: foot_x + off_x,
                min_y: foot_y + off_y,
                min_z: foot_z + off_z,
                max_x: foot_x + width - 1 + off_x,
                max_y: foot_y + height - 1 + off_y,
                max_z: foot_z + depth - 1 + off_z,
            },
            Dir::West => Self {
                min_x: foot_x - depth + 1 + off_z,
                min_y: foot_y + off_y,
                min_z: foot_z + off_x,
                max_x: foot_x + off_z,
                max_y: foot_y + height - 1 + off_y,
                max_z: foot_z + width - 1 + off_x,
            },
            Dir::East => Self {
                min_x: foot_x + off_z,
                min_y: foot_y + off_y,
                min_z: foot_z + off_x,
                max_x: foot_x + depth - 1 + off_z,
                max_y: foot_y + height - 1 + off_y,
                max_z: foot_z + width - 1 + off_x,
            },
            _ => Self {
                min_x: foot_x + off_x,
                min_y: foot_y + off_y,
                min_z: foot_z + off_z,
                max_x: foot_x + width - 1 + off_x,
                max_y: foot_y + height - 1 + off_y,
                max_z: foot_z + depth - 1 + off_z,
            },
        }
    }

    #[inline]
    pub const fn intersects(self, o: BoundingBox) -> bool {
        self.max_x >= o.min_x
            && self.min_x <= o.max_x
            && self.max_z >= o.min_z
            && self.min_z <= o.max_z
            && self.max_y >= o.min_y
            && self.min_y <= o.max_y
    }

    #[inline]
    pub const fn intersects_xz(self, min_x: i32, min_z: i32, max_x: i32, max_z: i32) -> bool {
        self.max_x >= min_x && self.min_x <= max_x && self.max_z >= min_z && self.min_z <= max_z
    }

    #[inline]
    pub const fn is_inside(self, (x, y, z): Pos) -> bool {
        x >= self.min_x && x <= self.max_x && z >= self.min_z && z <= self.max_z && y >= self.min_y && y <= self.max_y
    }

    #[inline]
    pub fn encapsulate(&mut self, o: BoundingBox) {
        self.min_x = self.min_x.min(o.min_x);
        self.min_y = self.min_y.min(o.min_y);
        self.min_z = self.min_z.min(o.min_z);
        self.max_x = self.max_x.max(o.max_x);
        self.max_y = self.max_y.max(o.max_y);
        self.max_z = self.max_z.max(o.max_z);
    }

    #[inline]
    pub fn encapsulate_pos(&mut self, (x, y, z): Pos) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.min_z = self.min_z.min(z);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
        self.max_z = self.max_z.max(z);
    }

    #[inline]
    pub const fn moved(self, dx: i32, dy: i32, dz: i32) -> Self {
        Self {
            min_x: self.min_x + dx,
            min_y: self.min_y + dy,
            min_z: self.min_z + dz,
            max_x: self.max_x + dx,
            max_y: self.max_y + dy,
            max_z: self.max_z + dz,
        }
    }

    #[inline]
    pub const fn inflated(self, by: i32) -> Self {
        Self {
            min_x: self.min_x - by,
            min_y: self.min_y - by,
            min_z: self.min_z - by,
            max_x: self.max_x + by,
            max_y: self.max_y + by,
            max_z: self.max_z + by,
        }
    }

    #[inline]
    pub const fn x_span(self) -> i32 {
        self.max_x - self.min_x + 1
    }

    #[inline]
    pub const fn y_span(self) -> i32 {
        self.max_y - self.min_y + 1
    }

    #[inline]
    pub const fn z_span(self) -> i32 {
        self.max_z - self.min_z + 1
    }

    #[inline]
    pub const fn center(self) -> Pos {
        (
            self.min_x + (self.max_x - self.min_x + 1) / 2,
            self.min_y + (self.max_y - self.min_y + 1) / 2,
            self.min_z + (self.max_z - self.min_z + 1) / 2,
        )
    }

    pub fn encompassing(boxes: impl IntoIterator<Item = BoundingBox>) -> Option<BoundingBox> {
        let mut it = boxes.into_iter();
        let mut acc = it.next()?;
        for b in it {
            acc.encapsulate(b);
        }
        Some(acc)
    }
}

/// Exact vanilla `StructureTemplate.transform(BlockPos, Mirror, Rotation, BlockPos)`.
#[inline]
pub const fn transform_pos((mut x, y, mut z): Pos, mirror: Mirror, rot: Rotation, (px, _, pz): Pos) -> Pos {
    match mirror {
        Mirror::LeftRight => z = -z,
        Mirror::FrontBack => x = -x,
        Mirror::None => {}
    }
    match rot {
        Rotation::Ccw90 => (px - pz + z, y, px + pz - x),
        Rotation::Cw90 => (px + pz - z, y, pz - px + x),
        Rotation::Cw180 => (px + px - x, y, pz + pz - z),
        Rotation::None => (x, y, z),
    }
}

/// Exact vanilla `StructureTemplate.transform(Vec3, Mirror, Rotation, BlockPos)`.
#[inline]
pub fn transform_vec3((mut x, y, mut z): (f64, f64, f64), mirror: Mirror, rot: Rotation, (px, _, pz): Pos) -> (f64, f64, f64) {
    match mirror {
        Mirror::LeftRight => z = 1.0 - z,
        Mirror::FrontBack => x = 1.0 - x,
        Mirror::None => {}
    }
    let (px, pz) = (px as f64, pz as f64);
    match rot {
        Rotation::Ccw90 => (px - pz + z, y, px + pz + 1.0 - x),
        Rotation::Cw90 => (px + pz + 1.0 - z, y, pz - px + x),
        Rotation::Cw180 => (px + px + 1.0 - x, y, pz + pz + 1.0 - z),
        Rotation::None => (x, y, z),
    }
}

/// Exact vanilla `StructureTemplate.getZeroPositionWithTransform`.
#[inline]
pub const fn zero_pos_with_transform((zx, zy, zz): Pos, mirror: Mirror, rot: Rotation, sx: i32, sz: i32) -> Pos {
    let sx = sx - 1;
    let sz = sz - 1;
    let mdx = if matches!(mirror, Mirror::FrontBack) { sx } else { 0 };
    let mdz = if matches!(mirror, Mirror::LeftRight) { sz } else { 0 };
    match rot {
        Rotation::Ccw90 => (zx + mdz, zy, zz + sx - mdx),
        Rotation::Cw90 => (zx + sz - mdz, zy, zz + mdx),
        Rotation::Cw180 => (zx + sx - mdx, zy, zz + sz - mdz),
        Rotation::None => (zx + mdx, zy, zz + mdz),
    }
}

/// Exact vanilla `StructureTemplate.getBoundingBox`.
#[inline]
pub const fn template_bounding_box(pos: Pos, rot: Rotation, pivot: Pos, mirror: Mirror, size: Pos) -> BoundingBox {
    let delta = (size.0 - 1, size.1 - 1, size.2 - 1);
    let c1 = transform_pos((0, 0, 0), mirror, rot, pivot);
    let c2 = transform_pos(delta, mirror, rot, pivot);
    BoundingBox::from_corners(c1, c2).moved(pos.0, pos.1, pos.2)
}

#[inline]
pub const fn add_pos(a: Pos, b: Pos) -> Pos {
    (a.0 + b.0, a.1 + b.1, a.2 + b.2)
}

#[inline]
pub const fn sub_pos(a: Pos, b: Pos) -> Pos {
    (a.0 - b.0, a.1 - b.1, a.2 - b.2)
}

/// Exact vanilla `StructurePiece` local-to-world coordinate helpers for oriented boxes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrientedBox {
    pub bb: BoundingBox,
    pub orientation: Option<Dir>,
}

impl OrientedBox {
    #[inline]
    pub const fn new(bb: BoundingBox, orientation: Option<Dir>) -> Self {
        Self { bb, orientation }
    }

    #[inline]
    pub const fn world_x(self, x: i32, z: i32) -> i32 {
        match self.orientation {
            Some(Dir::North | Dir::South) => self.bb.min_x + x,
            Some(Dir::West) => self.bb.max_x - z,
            Some(Dir::East) => self.bb.min_x + z,
            _ => x,
        }
    }

    #[inline]
    pub const fn world_y(self, y: i32) -> i32 {
        if self.orientation.is_none() {
            y
        } else {
            y + self.bb.min_y
        }
    }

    #[inline]
    pub const fn world_z(self, x: i32, z: i32) -> i32 {
        match self.orientation {
            Some(Dir::North) => self.bb.max_z - z,
            Some(Dir::South) => self.bb.min_z + z,
            Some(Dir::West | Dir::East) => self.bb.min_z + x,
            _ => z,
        }
    }

    #[inline]
    pub const fn world_pos(self, x: i32, y: i32, z: i32) -> Pos {
        (self.world_x(x, z), self.world_y(y), self.world_z(x, z))
    }

    /// Exact mirror/rotation of a block state as in `StructurePiece.placeBlock`.
    #[inline]
    pub fn transform_state(self, state: u16) -> u16 {
        let b = &rine_data::get().blocks;
        let (mirror, rot) = match self.orientation {
            Some(Dir::South) => (Mirror::LeftRight, Rotation::None),
            Some(Dir::West) => (Mirror::LeftRight, Rotation::Cw90),
            Some(Dir::East) => (Mirror::None, Rotation::Cw90),
            _ => (Mirror::None, Rotation::None),
        };
        let s = if mirror != Mirror::None { b.mirror_state(state, mirror.as_u8()) } else { state };
        if rot != Rotation::None { b.rotate_state(s, rot.as_u8()) } else { s }
    }
}

/// Fast AABB set for Jigsaw free-space subtraction (`Shapes.joinIsNotEmpty` on axis-aligned boxes).
///
/// Vanilla represents `free` as a `VoxelShape` starting as `outer_box - inner_box`, then subtracts
/// each placed piece's AABB (slightly deflated by `1e-7`). Since all coordinates are integers
/// (except the `1e-7` epsilon), we store the outer bounds plus a flat list of occupied boxes
/// (cutouts): an integer box `cand` (deflated by epsilon) fits inside `free` iff:
/// 1. `cand` lies completely within `outer`, AND
/// 2. `cand` does NOT strictly overlap ANY box in `occupied`!
///
/// Proof of exact equivalence to vanilla `Shapes.joinIsNotEmpty(free, cand_deflated, BooleanOp.ONLY_SECOND)`:
/// `ONLY_SECOND` is non-empty iff `cand_deflated` is NOT a subset of `free`.
/// Since `free = outer \ union(occupied)`, `cand_deflated ⊆ free` iff `cand_deflated ⊆ outer` AND
/// `cand_deflated ∩ occupied_i = ∅` for every `i`.
/// For integer boxes `[min, max+1)` deflated by `1e-7`, strict containment is `cand.min >= outer.min && cand.max <= outer.max`
/// and disjointness from `occ` is `!cand.intersects(occ)`!
/// This replaces vanilla's O(N^3) `ArrayVoxelShape` splits with an O(K) linear scan over ~20-120
/// packed `BoundingBox` structs (takes <100 ns!).
#[derive(Clone, Debug)]
pub struct FreeSpace {
    pub outer: BoundingBox,
    pub occupied: Vec<BoundingBox>,
}

impl FreeSpace {
    pub fn new(outer: BoundingBox, initial_occupied: BoundingBox) -> Self {
        Self { outer, occupied: vec![initial_occupied] }
    }

    /// True iff `cand` fits completely inside `outer` and does not overlap any occupied box.
    #[inline]
    pub fn fits(&self, cand: BoundingBox) -> bool {
        if cand.min_x < self.outer.min_x
            || cand.min_y < self.outer.min_y
            || cand.min_z < self.outer.min_z
            || cand.max_x > self.outer.max_x
            || cand.max_y > self.outer.max_y
            || cand.max_z > self.outer.max_z
        {
            return false;
        }
        for &occ in &self.occupied {
            if cand.intersects(occ) {
                return false;
            }
        }
        true
    }

    #[inline]
    pub fn subtract(&mut self, bb: BoundingBox) {
        self.occupied.push(bb);
    }
}
