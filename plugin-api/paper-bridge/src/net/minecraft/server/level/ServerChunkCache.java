package net.minecraft.server.level;

import net.minecraft.core.BlockPos;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.ChunkSource;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;

/** Vanilla 26.3 `net.minecraft.server.level.ServerChunkCache`. */
public class ServerChunkCache extends ChunkSource {
    public final ServerLevel level;
    public final ChunkMap chunkMap;
    private final ThreadedLevelLightEngine lightEngine;

    public ServerChunkCache(ServerLevel level, ChunkGenerator generator) {
        this.level = level;
        this.chunkMap = new ChunkMap(level, generator);
        this.lightEngine = this.chunkMap.getLightEngine();
    }

    @Override
    public ChunkAccess getChunk(int cx, int cz, ChunkStatus status, boolean load) {
        return level.getChunk(cx, cz, status, load);
    }

    @Override
    public LevelChunk getChunkNow(int cx, int cz) {
        return level.getChunk(cx, cz);
    }

    @Override
    public ThreadedLevelLightEngine getLightEngine() {
        return lightEngine;
    }

    public ChunkGenerator getGenerator() {
        return chunkMap.generator();
    }

    public void setChunkGenerator(ChunkGenerator generator) {
        chunkMap.setChunkGenerator(generator);
    }

    public void blockChanged(BlockPos pos) {
        lightEngine.checkBlock(pos);
    }

    @Override
    public int getLoadedChunksCount() {
        return chunkMap.size();
    }

    public boolean hasChunk(int cx, int cz) {
        return chunkMap.getVisibleChunkIfPresent(ChunkPos.asLong(cx, cz)) != null;
    }
}
