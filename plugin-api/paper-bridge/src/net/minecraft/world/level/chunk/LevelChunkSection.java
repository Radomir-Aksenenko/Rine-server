package net.minecraft.world.level.chunk;

import net.minecraft.core.Holder;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeResolver;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.block.state.BlockState;
import rine.paper.NativeBridge;

/**
 * Vanilla 26.3 {@code LevelChunkSection} backed by flat {@code short[4096]} blocks and {@code byte[64]} 4x4x4 biomes.
 * Lazy-loads from Rust via binary JNI on first read, and flushes dirty buffers back in single binary JNI calls.
 */
public class LevelChunkSection {
    private final String dimKey;
    private final int cx;
    private final int sectionY;
    private final int cz;
    private final short[] states = new short[4096];
    private final byte[] biomeIds = new byte[64];
    private final PalettedContainer<BlockState> container = new PalettedContainer<>(states);
    private final PalettedContainer<Holder<Biome>> biomes = new PalettedContainer<>(biomeIds);
    private boolean loaded = false;
    private boolean biomesLoaded = false;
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

    private void ensureBiomesLoaded() {
        if (biomesLoaded) return;
        biomesLoaded = true;
        byte[] fromRust = NativeBridge.getSectionBiomes(dimKey, cx, sectionY, cz);
        if (fromRust != null && fromRust.length == 64) {
            System.arraycopy(fromRust, 0, biomeIds, 0, 64);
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

    public PalettedContainer<Holder<Biome>> getBiomes() {
        ensureBiomesLoaded();
        return biomes;
    }

    public Holder<Biome> getNoiseBiome(int qx, int qy, int qz) {
        ensureBiomesLoaded();
        return biomes.get(qx & 3, qy & 3, qz & 3);
    }

    public void setNoiseBiome(int qx, int qy, int qz, Holder<Biome> biome) {
        ensureBiomesLoaded();
        biomes.set(qx & 3, qy & 3, qz & 3, biome);
    }

    public void fillBiomesFromNoise(BiomeResolver resolver, Climate.Sampler sampler, int qx, int qy, int qz) {
        ensureBiomesLoaded();
        for (int ly = 0; ly < 4; ly++) {
            for (int lz = 0; lz < 4; lz++) {
                for (int lx = 0; lx < 4; lx++) {
                    Holder<Biome> b = resolver.getNoiseBiome(qx + lx, qy + ly, qz + lz);
                    biomes.set(lx, ly, lz, b);
                }
            }
        }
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

    /** Pushes modified 4096-block and 64-biome arrays to Rust in binary JNI calls. */
    public void flush(boolean notifyClients) {
        if (container.isDirty()) {
            container.clearDirty();
            NativeBridge.setSectionBlocks(dimKey, cx, sectionY, cz, states, notifyClients);
        }
        if (biomes.isDirty()) {
            biomes.clearDirty();
            NativeBridge.setSectionBiomes(dimKey, cx, sectionY, cz, biomeIds, notifyClients);
        }
    }

    public int getSectionY() { return sectionY; }
}
