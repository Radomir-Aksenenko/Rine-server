package net.minecraft.server.level;

import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LightLayer;
import net.minecraft.world.level.chunk.DataLayer;
import net.minecraft.world.level.lighting.LevelLightEngine;
import rine.paper.NativeBridge;

import java.util.Collection;
import java.util.concurrent.CompletableFuture;
import java.util.function.Consumer;
import java.util.function.IntConsumer;

/** Vanilla 26.3 {@code net.minecraft.server.level.ThreadedLevelLightEngine} backed by Rine's NativeBridge. */
public class ThreadedLevelLightEngine extends LevelLightEngine implements AutoCloseable {
    public static final int DEFAULT_BATCH_SIZE = 1000;
    private final ChunkMap chunkMap;

    public ThreadedLevelLightEngine(String dimKey, ChunkMap chunkMap, boolean hasSkyLight) {
        super(dimKey, true, hasSkyLight);
        this.chunkMap = chunkMap;
    }

    public ChunkMap getChunkMap() { return chunkMap; }

    public CompletableFuture<Void> lightChunk(net.minecraft.world.level.chunk.ChunkAccess chunk, boolean lightEnabled) {
        if (chunk != null) {
            NativeBridge.relightChunks(dimKey, new long[] { chunk.getPos().toLong() }, true);
        }
        return CompletableFuture.completedFuture(null);
    }

    public int relight(Collection<ChunkPos> chunks, Consumer<ChunkPos> chunkLightCallback, IntConsumer onComplete) {
        if (chunks == null || chunks.isEmpty()) {
            if (onComplete != null) onComplete.accept(0);
            return 0;
        }
        long[] packed = new long[chunks.size()];
        int i = 0;
        for (ChunkPos cp : chunks) {
            packed[i++] = cp.toLong();
        }
        NativeBridge.relightChunks(dimKey, packed, true);
        if (chunkLightCallback != null) {
            for (ChunkPos cp : chunks) {
                chunkLightCallback.accept(cp);
            }
        }
        if (onComplete != null) {
            onComplete.accept(packed.length);
        }
        return packed.length;
    }

    @Override
    public void queueSectionData(LightLayer layer, SectionPos pos, DataLayer data) {
        super.queueSectionData(layer, pos, data);
    }

    @Override
    public void checkBlock(BlockPos pos) {
        super.checkBlock(pos);
    }

    @Override
    public void close() {}
}
