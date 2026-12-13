package net.minecraft.world.level;

import net.minecraft.core.BlockPos;
import net.minecraft.world.level.block.state.BlockState;

/** Vanilla 26.3 `net.minecraft.world.level.BlockGetter`. */
public interface BlockGetter extends LevelHeightAccessor {
    BlockState getBlockState(BlockPos pos);

    default int getLightEmission(BlockPos pos) {
        return 0;
    }
}
