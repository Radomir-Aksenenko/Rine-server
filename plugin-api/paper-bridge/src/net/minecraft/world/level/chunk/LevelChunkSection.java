package net.minecraft.world.level.chunk;

import net.minecraft.world.level.block.state.BlockState;
import rine.paper.NativeBridge;

/**
 * Vanilla 26.3 `LevelChunkSection` backed by a flat `short[4096]` YZX array.
 * Lazy-loads from Rust via binary JNI (`nativeGetSectionBlocks`) on first read,
 * and flushes all 4096 blocks back to Rust in one binary JNI call (`nativeSetSectionBlocks`).
 */
public class LevelChunkSection {
    private final String dimKey;
    private final int cx;
    private final int sectionY;
    private final int cz;
    private final short[] states = new short[4096];
    private final PalettedContainer<BlockState> container = new PalettedContainer<>(states);
    private boolean loaded = false;
    private short nonEmptyBlockCount = 0;

    public LevelChunkSection(String dimKey, int cx, int sectionY, int cz) {
        this.dimKey = dimKey;
        this.cx = cx;
        this.sectionY = sectionY;
        this.cz = cz;
    }

    private void ensureLoaded() {
        if (loaded) return;
        loaded = true;
        short[] fromRust = NativeBridge.getSectionBlocks(dimKey, cx, sectionY, cz);
        if (fromRust != null && fromRust.length == 4096) {
            System.arraycopy(fromRust, 0, states, 0, 4096);
            recalcBlockCounts();
        }
    }

    public BlockState getBlockState(int x, int y, int z) {
        ensureLoaded();
        return container.get(x, y, z);
    }

    public BlockState setBlockState(int x, int y, int z, BlockState state) {
        return setBlockState(x, y, z, state, true);
    }

    public BlockState setBlockState(int x, int y, int z, BlockState state, boolean useLocks) {
        ensureLoaded();
        BlockState old = container.getAndSet(x, y, z, state);
        if (old.isAir() && !state.isAir()) nonEmptyBlockCount++;
        else if (!old.isAir() && state.isAir() && nonEmptyBlockCount > 0) nonEmptyBlockCount--;
        return old;
    }

    public PalettedContainer<BlockState> getStates() {
        ensureLoaded();
        return container;
    }

    public boolean hasOnlyAir() {
        ensureLoaded();
        return nonEmptyBlockCount == 0;
    }

    public void recalcBlockCounts() {
        short c = 0;
        for (int i = 0; i < 4096; i++) {
            if (states[i] != 0) c++;
        }
        nonEmptyBlockCount = c;
    }

    /** Pushes the modified 4096-block section to Rust in a single binary JNI call. */
    public void flush(boolean notifyClients) {
        if (container.isDirty()) {
            container.clearDirty();
            NativeBridge.setSectionBlocks(dimKey, cx, sectionY, cz, states, notifyClients);
        }
    }

    public int getSectionY() { return sectionY; }
}
