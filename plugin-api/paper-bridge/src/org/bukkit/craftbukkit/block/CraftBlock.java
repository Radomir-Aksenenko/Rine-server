package org.bukkit.craftbukkit.block;

import net.minecraft.core.BlockPos;
import net.minecraft.world.level.block.state.BlockState;
import org.bukkit.block.Block;

import java.util.Objects;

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

    @Override
    public boolean equals(Object o) {
        if (this == o) return true;
        if (!(o instanceof Block other)) return false;
        return getX() == other.getX()
            && getY() == other.getY()
            && getZ() == other.getZ()
            && Objects.equals(getWorld(), other.getWorld());
    }

    @Override
    public int hashCode() {
        return Objects.hash(getWorld(), getX(), getY(), getZ());
    }
}
