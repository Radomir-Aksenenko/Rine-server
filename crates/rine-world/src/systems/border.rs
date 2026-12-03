//! Vanilla 26.3 `WorldBorder` physical collision shapes and entity/projectile
//! clamping (`WorldBorder.getCollisionShape`, `isWithinBounds`, `clampToBounds`,
//! `Entity.collide`).

/// Vanilla `WorldBorder` horizontal bounds `[min_x, max_x) x [min_z, max_z)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BorderBounds {
    pub min_x: f64,
    pub max_x: f64,
    pub min_z: f64,
    pub max_z: f64,
}

impl BorderBounds {
    pub const MAX_HALF_EXTENT: f64 = 29_999_984.0;
    const BOUND_EPS: f64 = 1.0e-5;

    #[inline]
    pub fn from_center_and_size(center_x: f64, center_z: f64, size: f64) -> Self {
        let half = size * 0.5;
        let min_x = (center_x - half).max(-Self::MAX_HALF_EXTENT);
        let max_x = (center_x + half).min(Self::MAX_HALF_EXTENT);
        let min_z = (center_z - half).max(-Self::MAX_HALF_EXTENT);
        let max_z = (center_z + half).min(Self::MAX_HALF_EXTENT);
        Self { min_x, max_x, min_z, max_z }
    }

    #[inline]
    pub const fn from_tuple((min_x, max_x, min_z, max_z): (f64, f64, f64, f64)) -> Self {
        Self { min_x, max_x, min_z, max_z }
    }

    /// Vanilla `WorldBorder.isWithinBounds(x, z, margin)`.
    #[inline]
    pub fn is_within_point(&self, x: f64, z: f64, margin: f64) -> bool {
        x >= self.min_x - margin
            && x < self.max_x + margin
            && z >= self.min_z - margin
            && z < self.max_z + margin
    }

    /// Vanilla `WorldBorder.isWithinBounds(AABB)`: checks entity AABB against `[min_x, max_x - 1e-5]`.
    #[inline]
    pub fn is_within_aabb(&self, min_x: f64, min_z: f64, max_x: f64, max_z: f64) -> bool {
        self.is_within_point(min_x, min_z, 0.0)
            && self.is_within_point(max_x - Self::BOUND_EPS, max_z - Self::BOUND_EPS, 0.0)
    }

    /// Vanilla `WorldBorder.getDistanceToBorder(x, z)` (positive inside, negative outside).
    #[inline]
    pub fn distance_to_border(&self, x: f64, z: f64) -> f64 {
        (x - self.min_x)
            .min(self.max_x - x)
            .min(z - self.min_z)
            .min(self.max_z - z)
    }

    /// Vanilla `WorldBorder.isInsideCloseToBorder(entity, aabb)`: true when entity collision
    /// queries must include the world border walls (`WorldBorder.getCollisionShape`).
    #[inline]
    pub fn is_inside_close_to_border(&self, x: f64, z: f64, width: f64) -> bool {
        let bb_max = width.max(1.0);
        self.distance_to_border(x, z) < bb_max * 2.0 && self.is_within_point(x, z, bb_max)
    }

    /// Vanilla `WorldBorder.getCollisionShape`: 4 wall AABBs `[min_x, min_y, min_z, max_x, max_y, max_z]`
    /// enclosing the border interior (West, East, North, South).
    pub fn collision_aabbs(&self) -> [[f64; 6]; 4] {
        let lo_x = self.min_x.floor();
        let hi_x = self.max_x.ceil();
        let lo_z = self.min_z.floor();
        let hi_z = self.max_z.ceil();
        const INF: f64 = 1.0e9;
        [
            [-INF, -INF, -INF, lo_x, INF, INF], // West wall (x <= min_x)
            [hi_x, -INF, -INF, INF, INF, INF],  // East wall (x >= max_x)
            [lo_x, -INF, -INF, hi_x, INF, lo_z], // North wall (z <= min_z)
            [lo_x, -INF, hi_z, hi_x, INF, INF],  // South wall (z >= max_z)
        ]
    }

    /// Clamps an entity with horizontal half-width `half_w` to stay within the border walls.
    #[inline]
    pub fn clamp_entity_pos(&self, pos: [f64; 3], half_w: f64) -> [f64; 3] {
        let lo_x = self.min_x + half_w;
        let hi_x = (self.max_x - half_w - Self::BOUND_EPS).max(lo_x);
        let lo_z = self.min_z + half_w;
        let hi_z = (self.max_z - half_w - Self::BOUND_EPS).max(lo_z);
        [pos[0].clamp(lo_x, hi_x), pos[1], pos[2].clamp(lo_z, hi_z)]
    }

    /// Resolves entity movement `from -> to` against the world border collision walls
    /// (matches Vanilla `Entity.collide` with `WorldBorder.getCollisionShape`):
    /// - Entities starting inside the border cannot cross outside (clamped flush to wall).
    /// - Entities already outside are allowed to walk back toward the border, but not further out.
    #[inline]
    pub fn clamp_movement(&self, from: [f64; 3], to: [f64; 3], half_w: f64) -> ([f64; 3], bool) {
        let lo_x = self.min_x + half_w;
        let hi_x = (self.max_x - half_w - Self::BOUND_EPS).max(lo_x);
        let lo_z = self.min_z + half_w;
        let hi_z = (self.max_z - half_w - Self::BOUND_EPS).max(lo_z);

        let mut nx = to[0];
        let mut nz = to[2];
        let mut collided = false;

        if from[0] >= lo_x && nx < lo_x {
            nx = lo_x;
            collided = true;
        } else if from[0] <= hi_x && nx > hi_x {
            nx = hi_x;
            collided = true;
        }
        if from[2] >= lo_z && nz < lo_z {
            nz = lo_z;
            collided = true;
        } else if from[2] <= hi_z && nz > hi_z {
            nz = hi_z;
            collided = true;
        }
        ([nx, to[1], nz], collided)
    }

    /// Clips a projectile/ender-pearl trajectory segment `from -> to` against the border walls.
    /// Returns `Some(clamped_hit_pos)` if the segment crosses outside the border, else `None`.
    pub fn clip_projectile_segment(&self, from: [f64; 3], to: [f64; 3]) -> Option<[f64; 3]> {
        if self.is_within_point(to[0], to[2], 0.0) {
            return None;
        }
        let dx = to[0] - from[0];
        let dz = to[2] - from[2];
        let mut t = 1.0f64;
        let max_x = self.max_x - Self::BOUND_EPS;
        let max_z = self.max_z - Self::BOUND_EPS;

        if dx < 0.0 && to[0] < self.min_x && from[0] >= self.min_x {
            t = t.min((self.min_x - from[0]) / dx);
        } else if dx > 0.0 && to[0] > max_x && from[0] <= max_x {
            t = t.min((max_x - from[0]) / dx);
        }
        if dz < 0.0 && to[2] < self.min_z && from[2] >= self.min_z {
            t = t.min((self.min_z - from[2]) / dz);
        } else if dz > 0.0 && to[2] > max_z && from[2] <= max_z {
            t = t.min((max_z - from[2]) / dz);
        }
        let t = t.clamp(0.0, 1.0);
        let hit = [
            (from[0] + dx * t).clamp(self.min_x, max_x),
            from[1] + (to[1] - from[1]) * t,
            (from[2] + dz * t).clamp(self.min_z, max_z),
        ];
        Some(hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_collision_clamps_player_movement_and_ender_pearl() {
        // `/worldborder set 20` centered at (0, 0) -> [-10, 10] x [-10, 10].
        let b = BorderBounds::from_center_and_size(0.0, 0.0, 20.0);
        assert_eq!(b.min_x, -10.0);
        assert_eq!(b.max_x, 10.0);

        // Player (half_w = 0.3) walking from x=9.0 -> x=12.0 is stopped at 9.7 - eps.
        let (clamped, hit) = b.clamp_movement([9.0, 64.0, 0.0], [12.0, 64.0, 0.0], 0.3);
        assert!(hit);
        assert!(clamped[0] <= 9.7 && clamped[0] > 9.699);

        // Player already outside (x=15.0) can still walk back inside to x=9.0.
        let (inward, hit_in) = b.clamp_movement([15.0, 64.0, 0.0], [9.0, 64.0, 0.0], 0.3);
        assert!(!hit_in);
        assert_eq!(inward[0], 9.0);

        // Ender pearl thrown from (8, 65, 0) to (16, 65, 0) clips right at x=10 - eps!
        let pearl_hit = b.clip_projectile_segment([8.0, 65.0, 0.0], [16.0, 65.0, 0.0]).expect("pearl hits border");
        assert!(pearl_hit[0] < 10.0 && pearl_hit[0] > 9.999);
        assert!(b.is_within_point(pearl_hit[0], pearl_hit[2], 0.0));

        // Collision AABBs enclose all 4 walls cleanly.
        let walls = b.collision_aabbs();
        assert_eq!(walls[0][3], -10.0); // west wall max_x
        assert_eq!(walls[1][0], 10.0);  // east wall min_x
        assert_eq!(walls[2][5], -10.0); // north wall max_z
        assert_eq!(walls[3][2], 10.0);  // south wall min_z
    }
}
