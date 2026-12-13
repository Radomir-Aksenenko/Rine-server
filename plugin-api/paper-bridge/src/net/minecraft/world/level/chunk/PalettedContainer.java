package net.minecraft.world.level.chunk;

import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.block.state.BlockState;

/**
 * High-speed flat-array {@code PalettedContainer<T>} for FAWE / WorldEdit / Iris / Terra NMS access.
 * Supports both 16x16x16 {@link BlockState} ({@code short[4096]}) and 4x4x4 {@code Holder<Biome>} ({@code byte[64]}).
 */
public class PalettedContainer<T> {
    private final short[] blockBacking;
    private final byte[] biomeBacking;
    private volatile boolean dirty = false;

    public PalettedContainer(short[] backing) {
        this.blockBacking = backing;
        this.biomeBacking = null;
    }

    public PalettedContainer(byte[] biomeBacking) {
        this.blockBacking = null;
        this.biomeBacking = biomeBacking;
    }

    public static int idx(int x, int y, int z) {
        return ((y & 15) << 8) | ((z & 15) << 4) | (x & 15);
    }

    public static int biomeIdx(int qx, int qy, int qz) {
        return ((qy & 3) << 4) | ((qz & 3) << 2) | (qx & 3);
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    public T get(int x, int y, int z) {
        if (blockBacking != null) {
            int id = blockBacking[idx(x, y, z)] & 0xFFFF;
            return (T) BlockState.byId(id);
        }
        int bid = biomeBacking[biomeIdx(x, y, z)] & 0xFF;
        return (T) Biome.byId(bid);
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    public T getAndSet(int x, int y, int z, T value) {
        if (blockBacking != null) {
            int i = idx(x, y, z);
            int old = blockBacking[i] & 0xFFFF;
            if (value instanceof BlockState bs) {
                blockBacking[i] = (short) bs.getStateId();
                dirty = true;
            }
            return (T) BlockState.byId(old);
        }
        int i = biomeIdx(x, y, z);
        int old = biomeBacking[i] & 0xFF;
        if (value instanceof net.minecraft.core.Holder h) {
            biomeBacking[i] = (byte) Biome.resolveId(h);
            dirty = true;
        }
        return (T) Biome.byId(old);
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    public void set(int x, int y, int z, T value) {
        if (blockBacking != null) {
            if (value instanceof BlockState bs) {
                blockBacking[idx(x, y, z)] = (short) bs.getStateId();
                dirty = true;
            }
        } else if (biomeBacking != null && value instanceof net.minecraft.core.Holder h) {
            biomeBacking[biomeIdx(x, y, z)] = (byte) Biome.resolveId(h);
            dirty = true;
        }
    }

    public short[] rawStates() { return blockBacking; }
    public byte[] rawBiomes() { return biomeBacking; }
    public boolean isDirty() { return dirty; }
    public void clearDirty() { dirty = false; }
    public void acquire() {}
    public void release() {}
}
