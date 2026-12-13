package net.minecraft.world.level;

import net.minecraft.core.BlockPos;

/** Vanilla-compatible `net.minecraft.world.level.ChunkPos`. */
public class ChunkPos {
    public final int x;
    public final int z;

    public ChunkPos(int x, int z) {
        this.x = x;
        this.z = z;
    }

    public ChunkPos(BlockPos pos) {
        this(pos.getX() >> 4, pos.getZ() >> 4);
    }

    public ChunkPos(long packed) {
        this((int) packed, (int) (packed >> 32));
    }

    public long toLong() {
        return asLong(x, z);
    }

    public static long asLong(int x, int z) {
        return (x & 0xFFFFFFFFL) | ((z & 0xFFFFFFFFL) << 32);
    }

    public int getMinBlockX() { return x << 4; }
    public int getMinBlockZ() { return z << 4; }
    public int getMaxBlockX() { return (x << 4) + 15; }
    public int getMaxBlockZ() { return (z << 4) + 15; }

    @Override
    public boolean equals(Object o) {
        return this == o || (o instanceof ChunkPos cp && x == cp.x && z == cp.z);
    }

    @Override
    public int hashCode() {
        return 31 * x + z;
    }

    @Override
    public String toString() {
        return "[" + x + ", " + z + "]";
    }
}
