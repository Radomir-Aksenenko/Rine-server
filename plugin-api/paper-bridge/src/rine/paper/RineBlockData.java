package rine.paper;

import org.bukkit.Material;
import org.bukkit.block.data.BlockData;

/** Lightweight Paper/Bukkit `BlockData` backed by Vanilla 26.3 blockstate spec strings. */
public final class RineBlockData {
    private final Material material;
    private final String spec;
    private final BlockData bukkit;

    private RineBlockData(Material material, String spec) {
        this.material = material != null ? material : Material.AIR;
        this.spec = (spec != null && !spec.isEmpty())
            ? spec
            : "minecraft:" + this.material.name().toLowerCase();
        this.bukkit = Proxies.implement(BlockData.class, this);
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
        return spec;
    }

    public String getAsString(boolean hideUnspecified) {
        return spec;
    }

    public boolean matches(BlockData other) {
        if (other == null) return false;
        return this.material == other.getMaterial() && this.spec.equals(other.getAsString());
    }

    public BlockData merge(BlockData other) {
        return other != null ? other.clone() : clone();
    }

    @Override
    public BlockData clone() {
        return new RineBlockData(material, spec).bukkit;
    }

    @Override
    public String toString() {
        return "RineBlockData{" + spec + "}";
    }
}
