package net.minecraft.world.level.chunk;

import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.status.ChunkStatus;

/** Vanilla 26.3 `net.minecraft.world.level.chunk.ImposterProtoChunk`. */
public class ImposterProtoChunk extends ProtoChunk {
    private final LevelChunk wrapped;

    public ImposterProtoChunk(LevelChunk wrapped) {
        super(wrapped.dimensionKey(), wrapped.getPos(), wrapped.getMinSectionY(), wrapped.getSectionsCount());
        this.wrapped = wrapped;
    }

    public LevelChunk getWrapped() {
        return wrapped;
    }

    @Override
    public ChunkStatus getPersistedStatus() {
        return ChunkStatus.FULL;
    }

    @Override
    public BlockState getBlockState(BlockPos pos) {
        return wrapped.getBlockState(pos);
    }

    @Override
    public BlockState setBlockState(BlockPos pos, BlockState state, boolean isMoving) {
        return wrapped.setBlockState(pos, state, isMoving);
    }

    @Override
    public Holder<Biome> getNoiseBiome(int quartX, int quartY, int quartZ) {
        return wrapped.getNoiseBiome(quartX, quartY, quartZ);
    }

    @Override
    public void setNoiseBiome(int quartX, int quartY, int quartZ, Holder<Biome> biome) {
        wrapped.setNoiseBiome(quartX, quartY, quartZ, biome);
    }
}
