package net.minecraft.core;

import java.util.Objects;

/** Vanilla-compatible `net.minecraft.core.BlockPos` for NMS plugins (FAWE, ProtocolLib, Citizens). */
public class BlockPos {
    public static final BlockPos ZERO = new BlockPos(0, 0, 0);

    protected int x;
    protected int y;
    protected int z;

    public BlockPos(int x, int y, int z) {
        this.x = x;
        this.y = y;
        this.z = z;
    }

    public static BlockPos containing(double x, double y, double z) {
        return new BlockPos((int) Math.floor(x), (int) Math.floor(y), (int) Math.floor(z));
    }

    public int getX() { return x; }
    public int getY() { return y; }
    public int getZ() { return z; }

    public BlockPos offset(int dx, int dy, int dz) {
        return (dx == 0 && dy == 0 && dz == 0) ? this : new BlockPos(x + dx, y + dy, z + dz);
    }

    public BlockPos above() { return offset(0, 1, 0); }
    public BlockPos below() { return offset(0, -1, 0); }
    public BlockPos north() { return offset(0, 0, -1); }
    public BlockPos south() { return offset(0, 0, 1); }
    public BlockPos west() { return offset(-1, 0, 0); }
    public BlockPos east() { return offset(1, 0, 0); }

    /** Vanilla 1.14+ bit-packed BlockPos: (x & 0x3FFFFFF) << 38 | (z & 0x3FFFFFF) << 12 | (y & 0xFFF). */
    public long asLong() {
        return (((long) x & 0x3FFFFFFL) << 38) | (((long) z & 0x3FFFFFFL) << 12) | ((long) y & 0xFFFL);
    }

    public static BlockPos of(long packed) {
        int x = (int) (packed >> 38);
        int y = (int) ((packed << 52) >> 52);
        int z = (int) ((packed << 26) >> 38);
        return new BlockPos(x, y, z);
    }

    public BlockPos immutable() {
        return getClass() == BlockPos.class ? this : new BlockPos(x, y, z);
    }

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof BlockPos bp)) return false;
        return x == bp.x && y == bp.y && z == bp.z;
    }

    @Override
    public int hashCode() {
        return Objects.hash(x, y, z);
    }

    @Override
    public String toString() {
        return "BlockPos{x=" + x + ", y=" + y + ", z=" + z + "}";
    }

    public static final class MutableBlockPos extends BlockPos {
        public MutableBlockPos() { super(0, 0, 0); }
        public MutableBlockPos(int x, int y, int z) { super(x, y, z); }
        public MutableBlockPos set(int x, int y, int z) {
            this.x = x; this.y = y; this.z = z;
            return this;
        }
    }
}
