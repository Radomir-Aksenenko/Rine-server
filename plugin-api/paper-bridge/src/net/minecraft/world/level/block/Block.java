package net.minecraft.world.level.block;

import net.minecraft.world.level.block.state.BlockState;
import rine.paper.NativeBridge;

import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla-compatible `net.minecraft.world.level.block.Block` backed by Rine's 26.3 block registry. */
public class Block {
    private static final Map<String, Block> BY_ID = new ConcurrentHashMap<>();
    private final String id;
    private volatile BlockState defaultState;

    public Block(String id) {
        this.id = id.contains(":") ? id : "minecraft:" + id;
    }

    public static Block byId(String id) {
        String norm = (id == null || id.isEmpty()) ? "minecraft:air" : (id.contains(":") ? id : "minecraft:" + id);
        return BY_ID.computeIfAbsent(norm, Block::new);
    }

    public String getRegistryName() { return id; }

    public BlockState defaultBlockState() {
        BlockState st = defaultState;
        if (st == null) {
            st = BlockState.ofSpec(id);
            defaultState = st;
        }
        return st;
    }

    public static int getId(BlockState state) {
        return state == null ? 0 : state.getStateId();
    }

    public static BlockState stateById(int stateId) {
        return BlockState.byId(stateId);
    }

    @Override
    public String toString() {
        return "Block{" + id + "}";
    }
}
