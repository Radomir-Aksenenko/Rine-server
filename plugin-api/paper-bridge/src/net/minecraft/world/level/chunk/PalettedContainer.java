package net.minecraft.world.level.chunk;

import net.minecraft.world.level.block.state.BlockState;

/**
 * High-speed flat-array `PalettedContainer<T>` for FAWE / WorldEdit NMS access.
 * Directly wraps the 4096-element YZX state array (`(y << 8) | (z << 4) | x`).
 */
public class PalettedContainer<T> {
    private final short[] backing;
    private volatile boolean dirty = false;

    public PalettedContainer(short[] backing) {
        this.backing = backing;
    }

    public static int idx(int x, int y, int z) {
        return ((y & 15) << 8) | ((z & 15) << 4) | (x & 15);
    }

    @SuppressWarnings("unchecked")
    public T get(int x, int y, int z) {
        int id = backing[idx(x, y, z)] & 0xFFFF;
        return (T) BlockState.byId(id);
    }

    @SuppressWarnings("unchecked")
    public T getAndSet(int x, int y, int z, T value) {
        int i = idx(x, y, z);
        int old = backing[i] & 0xFFFF;
        if (value instanceof BlockState bs) {
            backing[i] = (short) bs.getStateId();
            dirty = true;
        }
        return (T) BlockState.byId(old);
    }

    public void set(int x, int y, int z, T value) {
        if (value instanceof BlockState bs) {
            backing[idx(x, y, z)] = (short) bs.getStateId();
            dirty = true;
        }
    }

    public short[] rawStates() { return backing; }
    public boolean isDirty() { return dirty; }
    public void clearDirty() { dirty = false; }
    public void acquire() {}
    public void release() {}
}
