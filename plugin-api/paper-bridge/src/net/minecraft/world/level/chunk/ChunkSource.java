package net.minecraft.world.level.chunk;

import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.lighting.LevelLightEngine;

/** Vanilla 26.3 `net.minecraft.world.level.chunk.ChunkSource`. */
public abstract class ChunkSource {
    public abstract ChunkAccess getChunk(int cx, int cz, ChunkStatus status, boolean load);
    public abstract LevelLightEngine getLightEngine();
    public abstract int getLoadedChunksCount();

    public LevelChunk getChunk(int cx, int cz, boolean load) {
        return (LevelChunk) getChunk(cx, cz, ChunkStatus.FULL, load);
    }

    public LevelChunk getChunkNow(int cx, int cz) {
        return getChunk(cx, cz, false);
    }
}
