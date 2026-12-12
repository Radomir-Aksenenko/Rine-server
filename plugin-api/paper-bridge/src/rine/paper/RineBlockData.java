package rine.paper;

import org.bukkit.Material;
import org.bukkit.block.BlockFace;
import org.bukkit.block.data.Bisected;
import org.bukkit.block.data.BlockData;
import org.bukkit.block.data.Directional;
import org.bukkit.block.data.Openable;
import org.bukkit.block.data.Waterlogged;
import org.bukkit.block.data.type.Slab;
import org.bukkit.block.data.type.Stairs;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Paper/Bukkit `BlockData` backed by Vanilla 26.3 blockstate spec strings,
 * implementing key sub-interfaces (`Stairs`, `Slab`, `Bisected`, `Directional`, `Waterlogged`, `Openable`)
 * so plugins like GSit / WorldEdit can inspect and mutate block properties cleanly.
 */
public final class RineBlockData {
    private static final Set<BlockFace> HORIZONTAL_FACES = Set.of(
        BlockFace.NORTH, BlockFace.SOUTH, BlockFace.EAST, BlockFace.WEST
    );

    private final Material material;
    private final String baseId;
    private final Map<String, String> props = new LinkedHashMap<>();
    private final BlockData bukkit;

    private RineBlockData(Material material, String spec) {
        this.material = material != null ? material : Material.AIR;
        String raw = (spec != null && !spec.isEmpty())
            ? spec
            : "minecraft:" + this.material.name().toLowerCase();
        int br = raw.indexOf('[');
        if (br >= 0 && raw.endsWith("]")) {
            this.baseId = raw.substring(0, br);
            String body = raw.substring(br + 1, raw.length() - 1);
            if (!body.isEmpty()) {
                for (String kv : body.split(",")) {
                    int eq = kv.indexOf('=');
                    if (eq > 0) {
                        props.put(kv.substring(0, eq).trim(), kv.substring(eq + 1).trim());
                    }
                }
            }
        } else {
            this.baseId = raw;
        }
        String mn = this.material.name();
        List<Class<?>> extra = new ArrayList<>();
        if (mn.endsWith("_STAIRS")) {
            extra.add(Stairs.class);
        } else if (mn.endsWith("_SLAB")) {
            extra.add(Slab.class);
        } else {
            if (props.containsKey("facing") || mn.endsWith("_TRAPDOOR") || mn.endsWith("_DOOR") || mn.endsWith("_FENCE_GATE")) {
                extra.add(Directional.class);
            }
            if (props.containsKey("half") || mn.endsWith("_DOOR") || mn.endsWith("_TRAPDOOR")) {
                extra.add(Bisected.class);
            }
            if (props.containsKey("open") || mn.endsWith("_DOOR") || mn.endsWith("_TRAPDOOR") || mn.endsWith("_FENCE_GATE")) {
                extra.add(Openable.class);
            }
            if (props.containsKey("waterlogged")) {
                extra.add(Waterlogged.class);
            }
        }
        this.bukkit = Proxies.implement(BlockData.class, this, extra.toArray(new Class<?>[0]));
    }

    public static BlockData of(Material material) {
        return new RineBlockData(material, null).bukkit;
    }

    public static BlockData ofSpec(String spec) {
        Material m = RineWorld.materialFromState(spec);
        return new RineBlockData(m, spec).bukkit;
    }

    public static BlockData of(Material material, String data) {
        String base = "minecraft:" + (material != null ? material.name().toLowerCase() : "air");
        String full = (data != null && !data.isEmpty())
            ? (data.startsWith("[") ? base + data : data)
            : base;
        return new RineBlockData(material != null ? material : RineWorld.materialFromState(full), full).bukkit;
    }

    public Material getMaterial() {
        return material;
    }

    public String getAsString() {
        if (props.isEmpty()) return baseId;
        StringBuilder sb = new StringBuilder(baseId).append('[');
        boolean first = true;
        for (Map.Entry<String, String> e : props.entrySet()) {
            if (!first) sb.append(',');
            first = false;
            sb.append(e.getKey()).append('=').append(e.getValue());
        }
        return sb.append(']').toString();
    }

    public String getAsString(boolean hideUnspecified) {
        return getAsString();
    }

    public boolean matches(BlockData other) {
        if (other == null) return false;
        return this.material == other.getMaterial() && getAsString().equals(other.getAsString());
    }

    public BlockData merge(BlockData other) {
        return other != null ? other.clone() : clone();
    }

    // ---- Directional ----
    public BlockFace getFacing() {
        String f = props.getOrDefault("facing", "north").toUpperCase();
        try { return BlockFace.valueOf(f); } catch (IllegalArgumentException e) { return BlockFace.NORTH; }
    }
    public void setFacing(BlockFace face) {
        if (face != null) props.put("facing", face.name().toLowerCase());
    }
    public Set<BlockFace> getFaces() { return HORIZONTAL_FACES; }

    // ---- Bisected ----
    public Bisected.Half getHalf() {
        String h = props.getOrDefault("half", "bottom").toUpperCase();
        return "TOP".equals(h) || "UPPER".equals(h) ? Bisected.Half.TOP : Bisected.Half.BOTTOM;
    }
    public void setHalf(Bisected.Half half) {
        if (half != null) props.put("half", half == Bisected.Half.TOP ? "top" : "bottom");
    }

    // ---- Stairs ----
    public Stairs.Shape getShape() {
        String s = props.getOrDefault("shape", "straight").toUpperCase();
        try { return Stairs.Shape.valueOf(s); } catch (IllegalArgumentException e) { return Stairs.Shape.STRAIGHT; }
    }
    public void setShape(Stairs.Shape shape) {
        if (shape != null) props.put("shape", shape.name().toLowerCase());
    }

    // ---- Slab ----
    public Slab.Type getType() {
        String t = props.getOrDefault("type", "bottom").toUpperCase();
        try { return Slab.Type.valueOf(t); } catch (IllegalArgumentException e) { return Slab.Type.BOTTOM; }
    }
    public void setType(Slab.Type type) {
        if (type != null) props.put("type", type.name().toLowerCase());
    }

    // ---- Waterlogged ----
    public boolean isWaterlogged() {
        return "true".equalsIgnoreCase(props.get("waterlogged"));
    }
    public void setWaterlogged(boolean waterlogged) {
        props.put("waterlogged", Boolean.toString(waterlogged));
    }

    // ---- Openable ----
    public boolean isOpen() {
        return "true".equalsIgnoreCase(props.get("open"));
    }
    public void setOpen(boolean open) {
        props.put("open", Boolean.toString(open));
    }

    @Override
    public BlockData clone() {
        return new RineBlockData(material, getAsString()).bukkit;
    }

    @Override
    public String toString() {
        return "RineBlockData{" + getAsString() + "}";
    }
}
