package net.minecraft.world.level;

import net.minecraft.core.BlockPos;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.level.block.state.BlockState;

/** Vanilla 26.3 `net.minecraft.world.level.LevelAccessor`. */
public interface LevelAccessor extends LevelReader {
    boolean setBlock(BlockPos pos, BlockState state, int flags);
    boolean addFreshEntity(Entity entity);
}
