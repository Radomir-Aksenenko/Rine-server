package org.bukkit.craftbukkit.block;

import net.minecraft.core.BlockPos;
import net.minecraft.world.level.block.state.BlockState;
import org.bukkit.block.Block;

/** Genuine `org.bukkit.craftbukkit.block.CraftBlock` exposing `getNMS()` and `getPosition()`. */
public class CraftBlock extends CraftBlockBase {
    private final BlockPos position;
    private final BlockState nmsState;

    public CraftBlock(Block delegate, BlockPos position, BlockState nmsState) {
        super(delegate);
        this.position = position;
        this.nmsState = nmsState;
    }

    public BlockPos getPosition() { return position; }
    public BlockState getNMS() { return nmsState; }
}
