package net.minecraft.world.level.pathfinder;

import net.minecraft.core.BlockPos;

/** Vanilla 26.3 `net.minecraft.world.level.pathfinder.Node`. */
public class Node {
    public final int x;
    public final int y;
    public final int z;

    public Node(int x, int y, int z) {
        this.x = x;
        this.y = y;
        this.z = z;
    }

    public BlockPos asBlockPos() {
        return new BlockPos(x, y, z);
    }
}
