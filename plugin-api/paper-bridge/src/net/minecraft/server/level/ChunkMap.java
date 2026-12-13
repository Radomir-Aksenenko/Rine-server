package net.minecraft.server.level;

import it.unimi.dsi.fastutil.longs.Long2ObjectLinkedOpenHashMap;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.chunk.ChunkGenerator;
import rine.paper.NativeBridge;

/** Vanilla 26.3 `net.minecraft.server.level.ChunkMap` exposing chunk holders, lightEngine, and generator. */
public class ChunkMap {
    public final ServerLevel level;
    private final ThreadedLevelLightEngine lightEngine;
    private volatile ChunkGenerator generator;
    public final Long2ObjectLinkedOpenHashMap<ChunkHolder> updatingChunkMap = new Long2ObjectLinkedOpenHashMap<>();
    public volatile Long2ObjectLinkedOpenHashMap<ChunkHolder> visibleChunkMap = new Long2ObjectLinkedOpenHashMap<>();

    public ChunkMap(ServerLevel level, ChunkGenerator generator) {
        this.level = level;
        this.generator = generator;
        this.lightEngine = new ThreadedLevelLightEngine(level.dimensionKey(), this, level.dimensionType().hasSkyLight());
    }

    public ThreadedLevelLightEngine getLightEngine() { return lightEngine; }
    public ChunkGenerator generator() { return generator; }

    public void setChunkGenerator(ChunkGenerator generator) {
        if (generator != null) this.generator = generator;
    }

    public void refreshFromNative() {
        long[] loaded = NativeBridge.getLoadedChunks(level.dimensionKey());
        synchronized (updatingChunkMap) {
            for (long key : loaded) {
                updatingChunkMap.computeIfAbsent(key, k -> new ChunkHolder(new ChunkPos(k), level));
            }
            visibleChunkMap = new Long2ObjectLinkedOpenHashMap<>(updatingChunkMap);
        }
    }

    public ChunkHolder getVisibleChunkIfPresent(long chunkPos) {
        ChunkHolder h = visibleChunkMap.get(chunkPos);
        if (h != null) return h;
        refreshFromNative();
        return visibleChunkMap.get(chunkPos);
    }

    public ChunkHolder getUpdatingChunkIfPresent(long chunkPos) {
        ChunkHolder h = updatingChunkMap.get(chunkPos);
        if (h != null) return h;
        refreshFromNative();
        return updatingChunkMap.get(chunkPos);
    }

    public Iterable<ChunkHolder> getChunks() {
        refreshFromNative();
        return visibleChunkMap.values();
    }

    public int size() {
        refreshFromNative();
        return visibleChunkMap.size();
    }
}
