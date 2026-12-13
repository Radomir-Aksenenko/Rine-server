package net.minecraft.world.phys;

/** Vanilla 26.3 `net.minecraft.world.phys.AABB`. */
public class AABB {
    public final double minX;
    public final double minY;
    public final double minZ;
    public final double maxX;
    public final double maxY;
    public final double maxZ;

    public AABB(double minX, double minY, double minZ, double maxX, double maxY, double maxZ) {
        this.minX = Math.min(minX, maxX);
        this.minY = Math.min(minY, maxY);
        this.minZ = Math.min(minZ, maxZ);
        this.maxX = Math.max(minX, maxX);
        this.maxY = Math.max(minY, maxY);
        this.maxZ = Math.max(minZ, maxZ);
    }

    public static AABB ofSize(Vec3 center, double dx, double dy, double dz) {
        return new AABB(
            center.x - dx / 2.0, center.y - dy / 2.0, center.z - dz / 2.0,
            center.x + dx / 2.0, center.y + dy / 2.0, center.z + dz / 2.0
        );
    }

    public boolean intersects(AABB other) {
        return this.minX < other.maxX && this.maxX > other.minX
            && this.minY < other.maxY && this.maxY > other.minY
            && this.minZ < other.maxZ && this.maxZ > other.minZ;
    }

    public boolean contains(double x, double y, double z) {
        return x >= minX && x < maxX && y >= minY && y < maxY && z >= minZ && z < maxZ;
    }

    public AABB move(double dx, double dy, double dz) {
        return new AABB(minX + dx, minY + dy, minZ + dz, maxX + dx, maxY + dy, maxZ + dz);
    }
}
