package net.minecraft.world.level.chunk;

import net.minecraft.core.BlockPos;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.status.ChunkStatus;

/** Vanilla 26.3 `net.minecraft.world.level.chunk.ProtoChunk`. */
public class ProtoChunk extends ChunkAccess {
    private volatile ChunkStatus status = ChunkStatus.EMPTY;

    public ProtoChunk(String dimKey, ChunkPos chunkPos, int minSectionY, int sectionCount) {
        super(dimKey, chunkPos, minSectionY, sectionCount);
    }

    @Override
    public ChunkStatus getPersistedStatus() {
        return status;
    }

    public void setPersistedStatus(ChunkStatus status) {
        if (status != null) this.status = status;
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
