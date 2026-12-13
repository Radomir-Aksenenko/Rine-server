package net.minecraft.world.level.pathfinder;

import net.minecraft.core.BlockPos;

import java.util.List;

/** Vanilla 26.3 `net.minecraft.world.level.pathfinder.Path`. */
public class Path {
    private final List<Node> nodes;
    private final BlockPos target;
    private int nextNodeIndex;
    private final boolean reached;

    public Path(List<Node> nodes, BlockPos target, boolean reached) {
        this.nodes = nodes != null ? nodes : List.of();
        this.target = target;
        this.reached = reached;
    }

    public boolean isDone() { return nextNodeIndex >= nodes.size(); }
    public int getNodeCount() { return nodes.size(); }
    public Node getNode(int idx) { return nodes.get(idx); }
    public BlockPos getTarget() { return target; }
    public boolean canReach() { return reached; }
}
