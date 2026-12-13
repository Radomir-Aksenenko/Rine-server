package net.minecraft.world.level.block.state;

import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.properties.Property;
import rine.paper.NativeBridge;

import java.util.Map;
import java.util.Objects;
import java.util.TreeMap;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Vanilla 26.3 `BlockState` carrying both the exact numeric state ID (matching `rine_data::blocks`)
 * and the canonical block state string. Cached in L1 maps for zero-JNI repeated lookups.
 */
public final class BlockState extends StateHolder<Block, BlockState> {
    private static final Map<Integer, BlockState> BY_ID = new ConcurrentHashMap<>();
    private static final Map<String, BlockState> BY_SPEC = new ConcurrentHashMap<>();
    public static final BlockState AIR = new BlockState(0, "minecraft:air", Block.byId("minecraft:air"));

    static {
        BY_ID.put(0, AIR);
        BY_SPEC.put("minecraft:air", AIR);
    }

    private final int stateId;
    private final String spec;

    private BlockState(int stateId, String spec, Block block) {
        super(block);
        this.stateId = stateId;
        this.spec = spec;
    }

    public static BlockState byId(int stateId) {
        if (stateId <= 0) return AIR;
        return BY_ID.computeIfAbsent(stateId, id -> {
            String name = NativeBridge.blockStateName(id);
            String base = baseName(name);
            return new BlockState(id, name, Block.byId(base));
        });
    }

    public static BlockState ofSpec(String spec) {
        if (spec == null || spec.isEmpty() || spec.equals("minecraft:air") || spec.equals("air")) {
            return AIR;
        }
        String norm = spec.contains(":") ? spec : "minecraft:" + spec;
        return BY_SPEC.computeIfAbsent(norm, s -> {
            int resolved = NativeBridge.resolveBlockStateId(s);
            int id = resolved >= 0 ? resolved : Math.abs(s.hashCode() & 0x3FFF) + 1;
            BlockState st = new BlockState(id, s, Block.byId(baseName(s)));
            if (resolved >= 0) {
                BY_ID.putIfAbsent(resolved, st);
            }
            return st;
        });
    }

    private static String baseName(String spec) {
        int br = spec.indexOf('[');
        return br >= 0 ? spec.substring(0, br) : spec;
    }

    @Override
    public <T extends Comparable<T>, V extends T> BlockState setValue(Property<T> property, V value) {
        if (property == null || value == null) return this;
        String base = baseName(spec);
        TreeMap<String, String> props = new TreeMap<>();
        int br = spec.indexOf('[');
        if (br >= 0 && spec.endsWith("]")) {
            String raw = spec.substring(br + 1, spec.length() - 1);
            for (String kv : raw.split(",")) {
                int eq = kv.indexOf('=');
                if (eq > 0) {
                    props.put(kv.substring(0, eq).trim(), kv.substring(eq + 1).trim());
                }
            }
        }
        props.put(property.getName(), property.getName(value));
        StringBuilder sb = new StringBuilder(base).append('[');
        boolean first = true;
        for (Map.Entry<String, String> e : props.entrySet()) {
            if (!first) sb.append(',');
            first = false;
            sb.append(e.getKey()).append('=').append(e.getValue());
        }
        sb.append(']');
        return ofSpec(sb.toString());
    }

    public int getStateId() { return stateId; }
    public String getSpec() { return spec; }
    public Block getBlock() { return owner; }
    public boolean isAir() { return stateId == 0 || spec.equals("minecraft:air") || spec.equals("minecraft:cave_air") || spec.equals("minecraft:void_air"); }

    @Override
    public boolean equals(Object o) {
        return this == o || (o instanceof BlockState s && stateId == s.stateId && spec.equals(s.spec));
    }

    @Override
    public int hashCode() { return Objects.hash(stateId, spec); }

    @Override
    public String toString() { return "Block{" + spec + "}#" + stateId; }
}
