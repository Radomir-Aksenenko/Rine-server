package net.minecraft.core;

import net.minecraft.world.level.ChunkPos;

/** Vanilla 26.3 `net.minecraft.core.SectionPos`. */
public class SectionPos {
    public static final int SECTION_BITS = 4;
    public static final int SECTION_SIZE = 16;
    public static final int SECTION_MASK = 15;

    private final int x;
    private final int y;
    private final int z;

    private SectionPos(int x, int y, int z) {
        this.x = x;
        this.y = y;
        this.z = z;
    }

    public static SectionPos of(int x, int y, int z) {
        return new SectionPos(x, y, z);
    }

    public static SectionPos of(BlockPos pos) {
        return new SectionPos(blockToSectionCoord(pos.getX()), blockToSectionCoord(pos.getY()), blockToSectionCoord(pos.getZ()));
    }

    public static SectionPos of(ChunkPos chunkPos, int y) {
        return new SectionPos(chunkPos.x, y, chunkPos.z);
    }

    public static SectionPos of(long packed) {
        return new SectionPos(x(packed), y(packed), z(packed));
    }

    public static int blockToSectionCoord(int blockCoord) {
        return blockCoord >> SECTION_BITS;
    }

    public static int sectionToBlockCoord(int sectionCoord) {
        return sectionCoord << SECTION_BITS;
    }

    public static int sectionToBlockCoord(int sectionCoord, int offset) {
        return sectionToBlockCoord(sectionCoord) + offset;
    }

    public static int sectionRelative(int i) {
        return i & SECTION_MASK;
    }

    public static long asLong(int x, int y, int z) {
        long l = 0L;
        l |= (x & 4194303L) << 42;
        l |= (y & 1048575L);
        l |= (z & 4194303L) << 20;
        return l;
    }

    public static long asLong(BlockPos pos) {
        return asLong(blockToSectionCoord(pos.getX()), blockToSectionCoord(pos.getY()), blockToSectionCoord(pos.getZ()));
    }

    public static int x(long packed) { return (int) (packed << 0 >> 42); }
    public static int y(long packed) { return (int) (packed << 44 >> 44); }
    public static int z(long packed) { return (int) (packed << 22 >> 42); }

    public int x() { return x; }
    public int y() { return y; }
    public int z() { return z; }
    public int minBlockX() { return sectionToBlockCoord(x); }
    public int minBlockY() { return sectionToBlockCoord(y); }
    public int minBlockZ() { return sectionToBlockCoord(z); }
    public int maxBlockX() { return sectionToBlockCoord(x) + 15; }
    public int maxBlockY() { return sectionToBlockCoord(y) + 15; }
    public int maxBlockZ() { return sectionToBlockCoord(z) + 15; }
    public ChunkPos chunk() { return new ChunkPos(x, z); }
    public long asLong() { return asLong(x, y, z); }
    public BlockPos origin() { return new BlockPos(minBlockX(), minBlockY(), minBlockZ()); }

    @Override
    public boolean equals(Object o) {
        return this == o || (o instanceof SectionPos sp && x == sp.x && y == sp.y && z == sp.z);
    }

    @Override
    public int hashCode() {
        return (x * 31 + y) * 31 + z;
    }
}
