package org.bukkit.craftbukkit;

import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import org.bukkit.Chunk;

/** Genuine `org.bukkit.craftbukkit.CraftChunk` exposing `getHandle()` -> `LevelChunk` for FAWE. */
public class CraftChunk extends CraftChunkBase {
    private final LevelChunk handle;

    public CraftChunk(Chunk delegate, LevelChunk handle) {
        super(delegate);
        this.handle = handle;
    }

    public LevelChunk getHandle() { return handle; }
    public LevelChunk getHandle(ChunkStatus status) { return handle; }
}
