package net.minecraft.server.level;

import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.chunk.LevelChunk;

/** Vanilla 26.3 `net.minecraft.server.level.ChunkHolder`. */
public class ChunkHolder {
    private final ChunkPos pos;
    private final ServerLevel level;
    private volatile LevelChunk cachedChunk;

    public ChunkHolder(ChunkPos pos, ServerLevel level) {
        this.pos = pos;
        this.level = level;
    }

    public ChunkPos getPos() { return pos; }

    public LevelChunk getTickingChunk() {
        return getFullChunkNow();
    }

    public LevelChunk getFullChunkNow() {
        LevelChunk lc = cachedChunk;
        if (lc == null) {
            lc = level.getChunk(pos.x, pos.z);
            cachedChunk = lc;
        }
        return lc;
    }

    public LevelChunk getFullChunkNowUnchecked() {
        return getFullChunkNow();
    }

    public LevelChunk getChunkToSend() {
        return getFullChunkNow();
    }
}
