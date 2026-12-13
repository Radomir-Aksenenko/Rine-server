package net.minecraft.world.level.chunk;

import net.minecraft.core.BlockPos;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.status.ChunkStatus;

/** Vanilla 26.3 {@code LevelChunk} exposing 24 {@code LevelChunkSection}s and biomes for FAWE / Iris / Terra. */
public class LevelChunk extends ChunkAccess {
    private final ServerLevel level;

    public LevelChunk(ServerLevel level, ChunkPos pos) {
        super(
            level.dimensionKey(),
            pos,
            level.dimensionKey().equals("minecraft:overworld") ? -4 : 0,
            level.dimensionKey().equals("minecraft:overworld") ? 24 : 16
        );
        this.level = level;
    }

    public ServerLevel getLevel() { return level; }

    @Override
    public ChunkStatus getPersistedStatus() {
        return ChunkStatus.FULL;
    }

    @Override
    public BlockState getBlockState(BlockPos pos) {
        int idx = getSectionIndex(pos.getY());
        if (idx < 0 || idx >= sections.length) return BlockState.AIR;
        return sections[idx].getBlockState(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15);
    }

    @Override
    public BlockState setBlockState(BlockPos pos, BlockState state, boolean isMoving) {
        int idx = getSectionIndex(pos.getY());
        if (idx < 0 || idx >= sections.length) return BlockState.AIR;
        markUnsaved();
        return sections[idx].setBlockState(pos.getX() & 15, pos.getY() & 15, pos.getZ() & 15, state);
    }
}
