package org.bukkit.craftbukkit.util;

import net.minecraft.world.item.Item;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import org.bukkit.Material;

/** CraftBukkit `CraftMagicNumbers` bridge for FAWE / WorldEdit / ProtocolLib material <-> NMS lookups. */
public final class CraftMagicNumbers {
    public static final CraftMagicNumbers INSTANCE = new CraftMagicNumbers();

    private CraftMagicNumbers() {}

    public int getDataVersion() { return 5023; }

    public static Block getBlock(Material material) {
        if (material == null) return Block.byId("minecraft:air");
        return Block.byId("minecraft:" + material.name().toLowerCase());
    }

    public static Material getMaterial(Block block) {
        if (block == null) return Material.AIR;
        String id = block.getRegistryName();
        if (id.startsWith("minecraft:")) id = id.substring("minecraft:".length());
        Material m = Material.matchMaterial(id);
        return m != null ? m : Material.AIR;
    }

    public static Material getMaterial(BlockState state) {
        return state == null ? Material.AIR : getMaterial(state.getBlock());
    }

    public static Item getItem(Material material) {
        if (material == null) return Item.byId("minecraft:air");
        return Item.byId("minecraft:" + material.name().toLowerCase());
    }
}
