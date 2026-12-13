package net.minecraft.world.level.chunk;

import net.minecraft.core.BlockPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.state.BlockState;

/** Vanilla 26.3 `LevelChunk` exposing 24 `LevelChunkSection`s for FAWE / WorldEdit bulk edits. */
public class LevelChunk {
    private final ServerLevel level;
    private final ChunkPos chunkPos;
    private final int minSectionY;
    private final LevelChunkSection[] sections;
    private boolean unsaved = false;

    public LevelChunk(ServerLevel level, ChunkPos pos) {
        this.level = level;
        this.chunkPos = pos;
        boolean overworld = level.dimensionKey().equals("minecraft:overworld");
        this.minSectionY = overworld ? -4 : 0;
        int count = overworld ? 24 : 16;
        this.sections = new LevelChunkSection[count];
        for (int i = 0; i < count; i++) {
            this.sections[i] = new LevelChunkSection(level.dimensionKey(), pos.x, minSectionY + i, pos.z);
        }
    }

    public ServerLevel getLevel() { return level; }
    public ChunkPos getPos() { return chunkPos; }
    public LevelChunkSection[] getSections() { return sections; }
    public int getMinSectionY() { return minSectionY; }
    public int getSectionsCount() { return sections.length; }

    public int getSectionIndexFromSectionY(int sectionY) {
        return sectionY - minSectionY;
    }

    public int getSectionIndex(int blockY) {
        return (blockY >> 4) - minSectionY;
    }

    public LevelChunkSection getSection(int index) {
        return sections[index];
    }

    public BlockState getBlockState(BlockPos pos) {
        int idx = getSectionIndex(pos.getY());
        if (idx < 0 || idx >= sections.length) return BlockState.AIR;
        return sections[idx].getBlockState(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15);
    }

    public BlockState setBlockState(BlockPos pos, BlockState state, boolean isMoving) {
        int idx = getSectionIndex(pos.getY());
        if (idx < 0 || idx >= sections.length) return BlockState.AIR;
        unsaved = true;
        return sections[idx].setBlockState(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15, state);
    }

    public void markUnsaved() { this.unsaved = true; }
    public boolean isUnsaved() { return unsaved; }

    /** Flushes all modified sections to Rust in binary bulk JNI calls. */
    public void flushSections(boolean notifyClients) {
        for (LevelChunkSection sec : sections) {
            sec.flush(notifyClients);
        }
        unsaved = false;
    }
}
